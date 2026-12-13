#!/usr/bin/env bash
# 本地自用签名：用 Apple Development 证书重签已安装的 dsh-xlink。
# 仅解决本机 macOS 本地网络授权；公开发行仍需 Developer ID + 公证。
set -euo pipefail

APP="${DSH_XLINK_APP:-/Applications/dsh-xlink.app}"
CHECK=0
PAUSE=0
IDENTITY="${APPLE_SIGNING_IDENTITY:-}"

usage() {
  cat <<'EOF'
用法: sign-macos-local.sh [--check] [--pause] [APP_PATH]

用本机 Apple Development 证书重签已安装的 dsh-xlink.app。
  --check   只检查证书与应用，不修改
  --pause   结束后等待回车（供 .command 双击使用）
  APP_PATH  默认 /Applications/dsh-xlink.app

也可用 APPLE_SIGNING_IDENTITY 指定证书、DSH_XLINK_APP 指定应用路径。
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) CHECK=1; shift ;;
    --pause) PAUSE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    --*) echo "未知参数: $1" >&2; usage >&2; exit 2 ;;
    *) APP="$1"; shift ;;
  esac
done

die() { echo "错误: $*" >&2; exit 1; }
note() { echo "==> $*"; }

[[ "$(uname -s)" == "Darwin" ]] || die "仅支持 macOS"
[[ -d "$APP" ]] || die "找不到应用: $APP"
[[ -w "$APP" ]] || die "没有写权限: $APP（请用安装该应用的账号运行）"
command -v codesign >/dev/null 2>&1 || die "找不到 codesign，请安装 Xcode Command Line Tools"
command -v security >/dev/null 2>&1 || die "找不到 security"

version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist" 2>/dev/null || true)"
note "应用: $APP${version:+ ($version)}"

find_identity() {
  security find-identity -v -p codesigning 2>/dev/null \
    | sed -n 's/.*"\(Apple Development:.*\)"/\1/p' \
    | head -1
}

import_wwdr_g3() {
  local xcode_dev root wwdr keychain
  xcode_dev="$(xcode-select -p 2>/dev/null || true)"
  for root in /Applications/Xcode.app "${xcode_dev%/Contents/Developer}"; do
    [[ -d "$root" ]] || continue
    wwdr="$(find "$root" -name 'AppleWWDRCA-2030.cer' -print -quit 2>/dev/null || true)"
    [[ -n "$wwdr" ]] && break
  done
  [[ -n "${wwdr:-}" ]] || return 1
  keychain="$(security login-keychain 2>/dev/null | sed -E 's/^[[:space:]]*"(.*)"$/\1/' || true)"
  [[ -n "$keychain" ]] || keychain="$HOME/Library/Keychains/login.keychain-db"
  note "补装 Xcode 内置 WWDR G3 中间证书..."
  security import "$wwdr" -k "$keychain" >/dev/null 2>&1 || true
}

identity="${IDENTITY:-$(find_identity)}"
if [[ -z "$identity" ]]; then
  if (( CHECK )); then
    die "没有 Apple Development 证书；去掉 --check 运行一次可自动补装 Xcode 内置 WWDR G3。"
  fi
  import_wwdr_g3 || true
  identity="${IDENTITY:-$(find_identity)}"
fi
[[ -n "$identity" ]] || die "没有 Apple Development 证书。请在 Xcode → Settings → Accounts 登录 Apple ID，再 Manage Certificates → + → Apple Development。"

note "签名身份: $identity"

if (( CHECK )); then
  note "检查通过；未修改应用。"
  exit 0
fi

if pgrep -f "$APP/Contents/MacOS/" >/dev/null 2>&1; then
  note "应用正在运行；签名完成后需完全退出并重新打开。"
fi

# 上次 codesign 被中断时可能留下 cstemp，--deep 会把它当子组件。
find "$APP" -name '*.cstemp' -type f -delete 2>/dev/null || true

# shortcut: 当前 Tauri 包是扁平结构；以后加入 frameworks 时改成由内到外签名。
note "签名中（如弹出钥匙串授权，请点 Always Allow）..."
codesign --force --deep --sign "$identity" "$APP"

note "校验..."
codesign --verify --deep --strict --verbose=2 "$APP"
codesign -dv --verbose=4 "$APP" 2>&1 | sed -n -e 's/^Authority=/  /p' -e 's/^TeamIdentifier=/  /p' -e 's/^Identifier=/  /p'

echo
echo "完成。请完全退出 dsh-xlink 再重新打开。"
echo "若局域网仍不可用：系统设置 → 隐私与安全性 → 本地网络，把 dsh-xlink 关闭再打开（或删除条目后重开应用）。"
echo "提醒：这是自用签名（未公证），每次更新覆盖 app 后都要重跑；公开分发仍需 Developer ID + 公证。"

if (( PAUSE )); then
  read -r -p "按回车关闭..." _ || true
fi
