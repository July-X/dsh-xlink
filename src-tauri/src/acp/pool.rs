use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime};

use serde_json::json;

use super::rpc::{AgentChild, ExitHook, Frame, Handler, Reply, RpcError};
use super::verify::{self, AgentHandshake};

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(PartialEq, Eq)]
pub(super) struct Key {
    pub scope: String,
    pub project: PathBuf,
    pub program: PathBuf,
    pub version: String,
    pub modified: SystemTime,
    pub size: u64,
    pub login_generation: u64,
    pub args: Vec<&'static str>,
}

#[derive(Default)]
pub(super) struct Pool(Mutex<Weak<Frontend>>);

#[derive(Default)]
struct Routes {
    bindings: HashMap<u64, Route>,
    unclosed: HashSet<String>,
    exited: bool,
}

struct Route {
    remote: Option<String>,
    closing: bool,
    handler: Handler,
    on_exit: ExitHook,
}

impl Routes {
    fn handler(&self, remote: &str) -> Option<Handler> {
        self.bindings.values().find_map(|route| {
            (!route.closing && route.remote.as_deref() == Some(remote))
                .then(|| route.handler.clone())
        })
    }

    fn contains(&self, remote: &str) -> bool {
        self.unclosed.contains(remote)
            || self
                .bindings
                .values()
                .any(|route| route.remote.as_deref() == Some(remote))
    }

    fn bind(&mut self, generation: u64, remote: &str) -> bool {
        if self.contains(remote) {
            return false;
        }
        let Some(route) = self.bindings.get_mut(&generation) else {
            return false;
        };
        route.remote = Some(remote.to_owned());
        true
    }
}

fn route(routes: &Mutex<Routes>, frame: &Frame) -> Reply {
    let params = match frame {
        Frame::Request { params, .. } | Frame::Notification { params, .. } => params,
        Frame::Response { .. } => return Reply::Later,
    };
    let handler = params
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .and_then(|id| crate::lock(routes).handler(id));
    match handler {
        Some(handler) => handler(frame),
        None if matches!(frame, Frame::Request { .. }) => Reply::Now(Err(RpcError {
            code: -32602,
            message: "Missing or unknown ACP sessionId".into(),
        })),
        None => Reply::Later,
    }
}

struct Frontend {
    key: Key,
    agent: Arc<AgentChild>,
    handshake: AgentHandshake,
    routes: Arc<Mutex<Routes>>,
    setup: Mutex<()>,
    retired: AtomicBool,
}

impl Drop for Frontend {
    fn drop(&mut self) {
        // Its watcher joins readers after terminating the job. Dropping a lease may hold broker locks.
        self.agent.stop_managed_tree();
    }
}

impl Pool {
    pub(super) fn has_remote(&self, scope: &str, remote: &str) -> bool {
        let front = crate::lock(&self.0).upgrade();
        front.is_some_and(|front| {
            front.key.scope == scope
                && !front.agent.is_closed()
                && crate::lock(&front.routes).contains(remote)
        })
    }

    pub(super) fn lease(
        &self,
        key: Key,
        generation: u64,
        handler: Handler,
        on_exit: ExitHook,
    ) -> Option<Arc<Lease>> {
        let mut cached = crate::lock(&self.0);
        let front = match cached.upgrade() {
            Some(front) => {
                if front.key != key
                    || front.agent.is_closed()
                    || front.retired.load(Ordering::SeqCst)
                {
                    return None;
                }
                front
            }
            None => {
                let routes = Arc::new(Mutex::new(Routes::default()));
                let incoming = routes.clone();
                let exiting = routes.clone();
                let agent = AgentChild::spawn_managed(
                    &key.program,
                    &key.args,
                    &key.project,
                    Arc::new(move |frame| route(&incoming, frame)),
                    Arc::new(move |reason| {
                        let bindings = {
                            let mut routes = crate::lock(&exiting);
                            routes.exited = true;
                            std::mem::take(&mut routes.bindings)
                        };
                        for (_, binding) in bindings {
                            (binding.on_exit)(reason.clone());
                        }
                    }),
                )
                .map_err(|error| crate::shell::shell_events::record("acp-pool", &error))
                .ok()?;
                let handshake = verify::initialize(&agent)
                    .ok()
                    .map(|response| verify::parse_handshake(&response));
                let Some(handshake) = handshake.filter(|info| {
                    info.compatible
                        && info.resume
                        && info.close
                        && info.agent_version.as_deref() == Some(&key.version)
                }) else {
                    agent.close();
                    return None;
                };
                let front = Arc::new(Frontend {
                    key,
                    agent,
                    handshake,
                    routes,
                    setup: Mutex::new(()),
                    retired: AtomicBool::new(false),
                });
                crate::shell::shell_events::record("acp-pool", "Started shared ACP frontend");
                *cached = Arc::downgrade(&front);
                front
            }
        };
        {
            let mut routes = crate::lock(&front.routes);
            if routes.exited || front.agent.is_closed() {
                return None;
            }
            routes.bindings.insert(
                generation,
                Route {
                    remote: None,
                    closing: false,
                    handler,
                    on_exit,
                },
            );
        }
        Some(Arc::new(Lease {
            front,
            generation,
            opening: Mutex::new(()),
        }))
    }
}

pub(super) struct Lease {
    front: Arc<Frontend>,
    generation: u64,
    pub opening: Mutex<()>,
}

impl Lease {
    pub(super) fn agent(&self) -> Arc<AgentChild> {
        self.front.agent.clone()
    }

    pub(super) fn handshake(&self) -> AgentHandshake {
        self.front.handshake.clone()
    }

    pub(super) fn serialize_setup(&self) -> std::sync::MutexGuard<'_, ()> {
        crate::lock(&self.front.setup)
    }

    pub(super) fn has_remote(&self, remote: &str) -> bool {
        crate::lock(&self.front.routes).contains(remote)
    }

    pub(super) fn accepts_setup(&self) -> bool {
        !self.front.agent.is_closed() && !self.front.retired.load(Ordering::SeqCst)
    }

    pub(super) fn bind(&self, remote: &str) -> bool {
        let bound = crate::lock(&self.front.routes).bind(self.generation, remote);
        if bound {
            crate::shell::shell_events::record(
                "acp-pool",
                &format!("Bound generation {}", self.generation),
            );
        }
        bound
    }

    pub(super) fn retire(&self) {
        self.front.retired.store(true, Ordering::SeqCst);
    }

    pub(super) fn fence_remote(&self, remote: &str) {
        self.retire();
        crate::lock(&self.front.routes)
            .unclosed
            .insert(remote.to_owned());
    }

    pub(super) fn close(&self) {
        let remote = crate::lock(&self.front.routes)
            .bindings
            .get_mut(&self.generation)
            .and_then(|route| {
                route.closing = true;
                route.remote.clone()
            });
        if let Some(remote) = remote {
            if self
                .front
                .agent
                .request(
                    "session/close",
                    json!({"sessionId": remote}),
                    Some(CLOSE_TIMEOUT),
                )
                .is_err()
            {
                self.fence_remote(&remote);
            }
            self.front.agent.fail_session(&remote);
        }
        crate::lock(&self.front.routes)
            .bindings
            .remove(&self.generation);
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        crate::lock(&self.front.routes)
            .bindings
            .remove(&self.generation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn callbacks_require_a_known_session_on_this_frontend() {
        let routes = Mutex::new(Routes::default());
        for (generation, name) in [(1, "workbench"), (2, "side")] {
            let mut routes = crate::lock(&routes);
            routes.bindings.insert(
                generation,
                Route {
                    remote: None,
                    closing: false,
                    handler: Arc::new(move |_| Reply::Now(Ok(json!(name)))),
                    on_exit: Arc::new(|_| {}),
                },
            );
            assert!(routes.bind(generation, name));
        }
        assert!(!crate::lock(&routes).bind(2, "workbench"));
        let ask = |params| {
            route(
                &routes,
                &Frame::Request {
                    method: "session/request_permission".into(),
                    id: json!(1),
                    params,
                },
            )
        };
        for id in ["workbench", "side"] {
            let Reply::Now(Ok(value)) = ask(json!({"sessionId": id})) else {
                panic!("known route");
            };
            assert_eq!(value, id);
        }
        for params in [
            json!({}),
            json!({"sessionId":"other"}),
            json!({"sessionId":7}),
        ] {
            assert!(matches!(ask(params), Reply::Now(Err(error)) if error.code == -32602));
        }
        crate::lock(&routes).bindings.get_mut(&2).unwrap().closing = true;
        assert!(matches!(
            ask(json!({"sessionId":"side"})),
            Reply::Now(Err(_))
        ));
        assert!(crate::lock(&routes).contains("side"));
        assert!(matches!(
            route(
                &routes,
                &Frame::Notification {
                    method: "session/update".into(),
                    params: Value::Null,
                }
            ),
            Reply::Later
        ));
    }

    #[cfg(windows)]
    #[test]
    fn shared_close_drains_resume_and_frontend_exit_reaps_workers_and_waiters() {
        use std::path::Path;
        use std::sync::mpsc;
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

        if !crate::acp::stub_tests::node_available() {
            return;
        }
        let home = std::env::temp_dir().join(format!("acp-pool-test-{}", rand::random::<u64>()));
        std::fs::create_dir(&home).unwrap();
        let _isolated = crate::tests::scoped_xlink_home(&home);
        let cwd = std::env::temp_dir();
        let program = Path::new("node.exe");
        let pool = Pool::default();
        let (approval, approvals) = mpsc::channel();
        let (exit, exits) = mpsc::channel();
        let lease = |generation, scope: &str| {
            let approval = approval.clone();
            let exit = exit.clone();
            pool.lease(
                Key {
                    scope: scope.into(),
                    project: cwd.clone(),
                    program: program.into(),
                    version: "test".into(),
                    modified: SystemTime::UNIX_EPOCH,
                    size: 0,
                    login_generation: 0,
                    args: vec![concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/tests/fixtures/acp_pool_agent.mjs"
                    )],
                },
                generation,
                Arc::new(move |frame| {
                    if matches!(frame, Frame::Request { .. }) {
                        let _ = approval.send(generation);
                    }
                    Reply::Later
                }),
                Arc::new(move |_| {
                    let _ = exit.send(generation);
                }),
            )
        };
        let a = lease(1, "dsh:test").unwrap();
        let b = lease(2, "dsh:test").unwrap();
        assert!(lease(3, "dsh:other").is_none());
        let agent = a.agent();
        assert!(Arc::ptr_eq(&agent, &b.agent()));
        let request = |method, params| agent.request(method, params, Some(Duration::from_secs(8)));
        let resume = |lease: &Lease, id| {
            let response = request("session/resume", json!({"sessionId":id})).unwrap();
            assert!(lease.bind(id));
            response["worker"].as_u64().unwrap() as u32
        };
        let workbench = resume(&a, "workbench");
        std::thread::scope(|scope| {
            let opening = crate::lock(&b.opening);
            let (done, closed) = mpsc::channel();
            let lease = &b;
            scope.spawn(move || {
                let _opened = crate::lock(&lease.opening);
                lease.close();
                done.send(()).unwrap();
            });
            assert!(closed.recv_timeout(Duration::from_millis(40)).is_err());
            resume(&b, "side");
            drop(opening);
            closed.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        assert_eq!(
            request("test/ping", Value::Null).unwrap()["sessions"],
            json!(["workbench"])
        );
        drop(b);
        let b = lease(3, "dsh:test").unwrap();
        let side = resume(&b, "side");
        // SAFETY: these PIDs belong to the two workers just created by this stub.
        let handles = [workbench, side].map(|pid| unsafe { OpenProcess(0x00100000, 0, pid) });
        assert!(handles.iter().all(|handle| !handle.is_null()));
        std::thread::scope(|scope| {
            let a_prompt =
                scope.spawn(|| request("session/prompt", json!({"sessionId":"workbench"})));
            let b_prompt = scope.spawn(|| request("session/prompt", json!({"sessionId":"side"})));
            let mut pending = [0; 2];
            for item in &mut pending {
                *item = approvals.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            pending.sort();
            assert_eq!(pending, [1, 3]);
            agent.notify("test/exit", Value::Null).unwrap();
            assert!(a_prompt.join().unwrap().is_err());
            assert!(b_prompt.join().unwrap().is_err());
            let mut lost = [0; 2];
            for item in &mut lost {
                *item = exits.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            lost.sort();
            assert_eq!(lost, [1, 3]);
            assert!(!a.has_remote("workbench"));
            assert!(!b.has_remote("side"));
        });
        for handle in handles {
            // SAFETY: each handle was opened above and is closed just once.
            unsafe {
                let result = WaitForSingleObject(handle, 5000);
                CloseHandle(handle);
                assert_eq!(result, WAIT_OBJECT_0);
            }
        }
    }
}
