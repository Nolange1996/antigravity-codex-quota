#!/usr/bin/env bash
set -euo pipefail

REPO="${REPO:-Nolange1996/antigravity-codex-quota}"
VERSION="${VERSION:-latest}"
PLUGIN_DIR="${HOME}/.gemini/config/plugins/codex-quota"
BIN_DIR="${PLUGIN_DIR}/bin"
ASSETS_DIR="${PLUGIN_DIR}/assets"
SKILLS_DIR="${PLUGIN_DIR}/skills/codex-quota"
BIN_TARGET="${BIN_DIR}/codex-quota-mcp"

echo "==> Installing Antigravity Codex Quota HUD to ${PLUGIN_DIR}"

if command -v codex >/dev/null 2>&1; then
  echo "    Found Codex CLI: $(command -v codex)"
else
  echo "Warning: 'codex' CLI not found in PATH. Install OpenAI Codex CLI and sign in with ChatGPT." >&2
fi

mkdir -p "${BIN_DIR}" "${ASSETS_DIR}" "${SKILLS_DIR}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ -f "${SCRIPT_DIR}/Cargo.toml" && "${FORCE_DOWNLOAD:-0}" != "1" ]]; then
  echo "==> Building native Rust binary from local source..."
  (cd "${SCRIPT_DIR}" && cargo build --release)
  cp "${SCRIPT_DIR}/target/release/codex-quota-mcp" "${BIN_TARGET}"
  chmod +x "${BIN_TARGET}"
  cp "${SCRIPT_DIR}/plugin/plugin.json" "${PLUGIN_DIR}/plugin.json"
  cp "${SCRIPT_DIR}/plugin/assets/logo.svg" "${ASSETS_DIR}/logo.svg"
  cp "${SCRIPT_DIR}/plugin/skills/codex-quota/SKILL.md" "${SKILLS_DIR}/SKILL.md"
else
  OS="$(uname -s)"
  ARCH="$(uname -m)"
  case "${OS}-${ARCH}" in
    Darwin-arm64) ASSET="codex-quota-mcp-aarch64-apple-darwin" ;;
    Darwin-x86_64) ASSET="codex-quota-mcp-x86_64-apple-darwin" ;;
    Linux-x86_64) ASSET="codex-quota-mcp-x86_64-unknown-linux-gnu" ;;
    *)
      echo "Unsupported prebuilt target ${OS}-${ARCH}. Clone the repo and run 'cargo build --release' instead." >&2
      exit 1
      ;;
  esac

  if [[ "${VERSION}" == "latest" ]]; then
    BASE_URL="https://github.com/${REPO}/releases/latest/download"
  else
    BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
  fi
  RAW_BASE="https://raw.githubusercontent.com/${REPO}/main"

  echo "==> Downloading ${ASSET}..."
  curl -fsSL "${BASE_URL}/${ASSET}" -o "${BIN_TARGET}"
  chmod +x "${BIN_TARGET}"
  curl -fsSL "${RAW_BASE}/plugin/plugin.json" -o "${PLUGIN_DIR}/plugin.json"
  curl -fsSL "${RAW_BASE}/plugin/assets/logo.svg" -o "${ASSETS_DIR}/logo.svg"
  curl -fsSL "${RAW_BASE}/plugin/skills/codex-quota/SKILL.md" -o "${SKILLS_DIR}/SKILL.md"
fi

cat > "${PLUGIN_DIR}/mcp_config.json" <<EOF
{
  "mcpServers": {
    "codex_quota": {
      "command": "${BIN_TARGET}",
      "args": ["--data-dir=\${PLUGIN_DATA}"]
    }
  }
}
EOF

echo "Done! Open Antigravity and click '+' in the side pane -> 'Codex 额度'."
