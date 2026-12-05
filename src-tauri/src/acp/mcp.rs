//! The ACP child gets a fixed stdio command and a turn-scoped credential.
use std::io::{BufRead, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use super::workspace_read::{RelativeFile, Search, Workspace};

const FLAG: &str = "--xlink-acp-goal-stdio";
const SERVER: &str = "xlink-dsh";
const TOOL: &str = "get_goal";
pub(super) const APPROVAL_TITLE: &str = "Run mcp_xlink-dsh_get_goal";
const READ_TOOL: &str = "read_workspace_file";
const READ_APPROVAL: &str = "Run mcp_xlink-dsh_read_workspace_file";
const SEARCH_TOOL: &str = "search_workspace";
const SEARCH_APPROVAL: &str = "Run mcp_xlink-dsh_search_workspace";
pub(crate) const ROUTE: &str = "/v1/acp-goal-call";
pub(crate) const READ_ROUTE: &str = "/v1/acp-workspace-read";
const MAX_FRAME: u64 = 64 * 1024;
pub(super) const MAX_CALL: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ToolCall {
    Goal,
    Read(RelativeFile),
    Search(Search),
}

impl ToolCall {
    pub(super) fn parse(name: &str, arguments: &Value) -> Option<Self> {
        let arguments = arguments.as_object()?;
        match name {
            TOOL if arguments.is_empty() => Some(Self::Goal),
            READ_TOOL if arguments.len() == 1 => Some(Self::Read(RelativeFile::parse(
                arguments.get("file_path")?.as_str()?,
            )?)),
            SEARCH_TOOL if arguments.len() == 2 => Some(Self::Search(Search::parse(
                arguments.get("directory")?.as_str()?,
                arguments.get("query")?.as_str()?,
            )?)),
            _ => None,
        }
    }

    pub(super) fn permission(tool: &Value) -> Option<Option<Self>> {
        match tool["title"].as_str()? {
            APPROVAL_TITLE => Some(Some(Self::Goal)),
            READ_APPROVAL => Some(
                tool["rawInput"]["file_path"]
                    .as_str()
                    .and_then(RelativeFile::parse)
                    .map(Self::Read),
            ),
            SEARCH_APPROVAL => Some((|| {
                let arguments = &tool["rawInput"];
                Search::parse(
                    arguments["directory"].as_str()?,
                    arguments["query"].as_str()?,
                )
                .map(Self::Search)
            })()),
            _ => None,
        }
    }

    fn wire(&self) -> Value {
        match self {
            Self::Goal => json!({"name":TOOL,"arguments":{}}),
            Self::Read(path) => json!({"name":READ_TOOL,"arguments":{"file_path":path.as_str()}}),
            Self::Search(search) => {
                json!({"name":SEARCH_TOOL,"arguments":{"directory":search.directory(),"query":search.query()}})
            }
        }
    }

    pub(super) fn run_workspace(&self, workspace: &Workspace) -> Option<String> {
        match self {
            Self::Read(path) => workspace.read(path),
            Self::Search(search) => workspace.search(search),
            Self::Goal => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Tools {
    goal: bool,
    workspace: bool,
    search: bool,
}

impl Tools {
    fn mask(self) -> u8 {
        u8::from(self.goal) | (u8::from(self.workspace) << 1) | (u8::from(self.search) << 2)
    }

    fn from_mask(value: &str) -> Option<Self> {
        let mask = match value {
            "goal" => 1,
            "workspace" => 2,
            "both" => 3,
            _ => value
                .parse::<u8>()
                .ok()
                .filter(|mask| (1..=7).contains(mask))?,
        };
        Some(Self {
            goal: mask & 1 != 0,
            workspace: mask & 2 != 0,
            search: mask & 4 != 0,
        })
    }

    fn allows(self, call: &ToolCall) -> bool {
        match call {
            ToolCall::Goal => self.goal,
            ToolCall::Read(_) => self.workspace,
            ToolCall::Search(_) => self.search,
        }
    }
}

fn default_goal() -> bool {
    true
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GoalTarget {
    port: u16,
    secret: String,
    #[serde(default = "default_goal")]
    goal: bool,
    #[serde(default, rename = "workspaceRead")]
    pub(super) workspace_read: bool,
    #[serde(default, rename = "workspaceSearch")]
    pub(super) workspace_search: bool,
}

impl GoalTarget {
    pub(super) fn is_valid(&self) -> bool {
        self.port != 0 && valid_secret(&self.secret)
    }

    pub(super) fn invoke(&self, call: &ToolCall, ticket: Option<&str>) -> Value {
        let (route, payload) = match call {
            ToolCall::Goal => ("/goal", None),
            ToolCall::Read(path) => (
                "/workspace",
                Some(json!({"file_path":path.as_str(),"ticket":ticket})),
            ),
            ToolCall::Search(search) => (
                "/search",
                Some(
                    json!({"directory":search.directory(),"query":search.query(),"ticket":ticket}),
                ),
            ),
        };
        request(self.port, route, &self.secret, payload)
    }
}

pub(super) struct GoalBridge {
    pub(super) scope: String,
    pub(super) target: GoalTarget,
    pub(super) secret: String,
    pub(super) approved: Option<ToolCall>,
    pub(super) workspace: Option<Arc<Workspace>>,
    pub(super) reader: Option<(String, ToolCall)>,
    pub(super) search_available: bool,
    port: u16,
}

impl GoalBridge {
    pub(super) fn new(scope: &str, port: u16, target: GoalTarget) -> Self {
        Self {
            scope: scope.to_owned(),
            target,
            secret: new_secret(),
            approved: None,
            workspace: None,
            reader: None,
            search_available: false,
            port,
        }
    }

    fn tools(&self) -> Tools {
        Tools {
            goal: self.target.goal,
            workspace: self.target.workspace_read && self.workspace.is_some(),
            search: self.search_available,
        }
    }

    pub(super) fn allows(&self, call: &ToolCall) -> bool {
        self.tools().allows(call)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tools().mask() == 0
    }

    pub(super) fn for_launch(mut self, full_access: bool) -> Option<Self> {
        if full_access {
            // The CLI skips the per-call approval required by both workspace operations.
            self.workspace = None;
            self.search_available = false;
        }
        (!self.is_empty()).then_some(self)
    }

    pub(super) fn server(&self) -> Result<Value, String> {
        let command =
            std::env::current_exe().map_err(|error| format!("无法定位 Xlink MCP 入口：{error}"))?;
        Ok(json!([{
            "name": SERVER,
            "command": super::native::display_path(&command),
            "args": [FLAG, &self.port.to_string(), &self.secret, &self.tools().mask().to_string()],
            "env": []
        }]))
    }
}

pub(super) fn new_secret() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn valid_secret(secret: &str) -> bool {
    secret.len() == 32 && secret.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn failure() -> Value {
    json!({
        "isError": true,
        "content": [{"type":"text","text":"The DSH tool was denied or is unavailable in the current turn."}]
    })
}

fn request(port: u16, route: &str, secret: &str, payload: Option<Value>) -> Value {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(185)))
        .build()
        .into();
    let request = agent
        .post(format!("http://127.0.0.1:{port}{route}"))
        .header("Authorization", &format!("Bearer {secret}"));
    let Ok(mut response) = (match payload {
        Some(body) => request.send_json(body),
        None => request.send_empty(),
    }) else {
        return failure();
    };
    response
        .body_mut()
        .with_config()
        .limit(MAX_FRAME)
        .read_json::<Value>()
        .unwrap_or_else(|_| failure())
}

/// Handle before Tauri initialization. The subprocess never resolves a tool path.
pub(crate) fn run_stdio_if_requested() -> bool {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !args.first().is_some_and(|arg| arg == FLAG) {
        return false;
    }
    if let [_, port, secret, mask] = args.as_slice() {
        let port = port.to_str().and_then(|port| port.parse::<u16>().ok());
        if let (Some(port), Some(secret)) = (
            port.filter(|n| *n != 0),
            secret.to_str().filter(|s| valid_secret(s)),
        ) {
            let Some(tools) = mask.to_str().and_then(Tools::from_mask) else {
                return true;
            };
            let _ = run_stdio(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
                tools,
                |call| request(port, ROUTE, secret, Some(call.wire())),
            );
        }
    }
    true
}

fn run_stdio(
    mut input: impl BufRead,
    mut output: impl Write,
    tools: Tools,
    invoke: impl Fn(ToolCall) -> Value,
) -> std::io::Result<()> {
    let mut frame = Vec::new();
    let mut initialized = false;
    loop {
        frame.clear();
        if input
            .by_ref()
            .take(MAX_FRAME + 1)
            .read_until(b'\n', &mut frame)?
            == 0
            || frame.len() as u64 > MAX_FRAME
        {
            return Ok(());
        }
        let Ok(request) = serde_json::from_slice::<Value>(&frame) else {
            continue;
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") => {
                initialized = true;
                let protocol = match params["protocolVersion"].as_str() {
                    Some("2024-11-05") => "2024-11-05",
                    Some("2025-03-26") => "2025-03-26",
                    Some("2025-06-18") => "2025-06-18",
                    _ => "2025-11-25",
                };
                Some(
                    json!({"protocolVersion":protocol,"capabilities":{"tools":{}},"serverInfo":{"name":SERVER,"version":"1"}}),
                )
            }
            Some("ping") if initialized => Some(json!({})),
            Some("tools/list") if initialized => {
                let mut definitions = Vec::new();
                if tools.goal {
                    definitions.push(json!({
                        "name":TOOL,
                        "description":"Read the saved goal and progress of this DSH conversation.",
                        "inputSchema":{"type":"object","properties":{},"additionalProperties":false}
                    }));
                }
                if tools.workspace {
                    definitions.push(json!({
                        "name":READ_TOOL,
                        "description":"Read a small UTF-8 text file within this DSH conversation's workspace.",
                        "inputSchema":{"type":"object","properties":{"file_path":{"type":"string","description":"Path relative to the current workspace"}},"required":["file_path"],"additionalProperties":false}
                    }));
                }
                if tools.search {
                    definitions.push(json!({
                        "name":SEARCH_TOOL,
                        "description":"Find literal case-sensitive text in small UTF-8 source and documentation files directly inside one directory of the current Git workspace.",
                        "inputSchema":{"type":"object","properties":{
                            "directory":{"type":"string","description":"Relative directory or '.' for the workspace root"},
                            "query":{"type":"string","description":"Single-line literal text, up to 128 UTF-8 bytes"}
                        },"required":["directory","query"],"additionalProperties":false}
                    }));
                }
                Some(json!({"tools": definitions}))
            }
            Some("tools/call") if initialized => Some(
                parse_call(params)
                    .filter(|call| tools.allows(call))
                    .map_or_else(failure, &invoke),
            ),
            _ => None,
        };
        let response = match result {
            Some(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            None => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not available"}})
            }
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
}

pub(super) fn parse_call(params: &Value) -> Option<ToolCall> {
    let fields = params.as_object()?;
    if !fields
        .keys()
        .all(|key| matches!(key.as_str(), "name" | "arguments" | "_meta"))
    {
        return None;
    }
    ToolCall::parse(
        params["name"].as_str()?,
        fields.get("arguments").unwrap_or(&json!({})),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn goal_mcp_publishes_only_an_argumentless_read() {
        let frames = [
            json!({"id":1,"method":"server/discover"}),
            json!({"id":2,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            json!({"id":3,"method":"tools/list"}),
            json!({"id":4,"method":"tools/call","params":{"name":"get_goal","arguments":{"file_path":"elsewhere"}}}),
            json!({"id":5,"method":"tools/call","params":{"name":"update_goal","arguments":{}}}),
            json!({"id":6,"method":"tools/call","params":{"name":"get_goal","arguments":{}}}),
        ];
        let input = frames.map(|request| request.to_string() + "\n").concat();
        let mut output = Vec::new();
        let calls = Cell::new(0);
        run_stdio(
            input.as_bytes(),
            &mut output,
            Tools {
                goal: true,
                workspace: false,
                search: false,
            },
            |_| {
                calls.set(calls.get() + 1);
                json!({"content":[{"type":"text","text":"goal fixture"}]})
            },
        )
        .unwrap();
        let replies: Vec<Value> = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies[0]["error"]["code"], -32601);
        assert_eq!(replies[1]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(replies[2]["result"]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(replies[2]["result"]["tools"][0]["name"], TOOL);
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(replies[4]["result"]["isError"], true);
        assert_eq!(replies[5]["result"]["content"][0]["text"], "goal fixture");
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn search_stdio_accepts_only_the_enabled_literal_operation() {
        let tools = Tools::from_mask("4").unwrap();
        for mask in 1..=7 {
            assert_eq!(Tools::from_mask(&mask.to_string()).unwrap().mask(), mask);
        }
        let frames = [
            json!({"id":1,"method":"initialize"}),
            json!({"id":2,"method":"tools/list"}),
            json!({"id":3,"method":"tools/call","params":{"name":SEARCH_TOOL,"arguments":{"directory":".","query":"foo"}}}),
            json!({"id":4,"method":"tools/call","params":{"name":SEARCH_TOOL,"arguments":{"directory":".","query":"foo","command":"anything"}}}),
            json!({"id":5,"method":"tools/call","params":{"name":SEARCH_TOOL,"arguments":{"directory":"../outside","query":"foo"}}}),
            json!({"id":6,"method":"tools/call","params":{"name":READ_TOOL,"arguments":{"file_path":"file.txt"}}}),
        ];
        let input = frames.map(|request| request.to_string() + "\n").concat();
        let mut output = Vec::new();
        let invoked = Cell::new(0);
        run_stdio(input.as_bytes(), &mut output, tools, |call| {
            invoked.set(invoked.get() + 1);
            assert_eq!(call, ToolCall::Search(Search::parse(".", "foo").unwrap()));
            json!({"content":[]})
        })
        .unwrap();
        let output = String::from_utf8(output).unwrap();
        let replies: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(replies[1]["result"]["tools"][0]["name"], SEARCH_TOOL);
        assert_eq!(invoked.get(), 1);
        assert!(replies[3..]
            .iter()
            .all(|reply| reply["result"]["isError"] == true));
    }
}
