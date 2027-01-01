#!/usr/bin/env python3
"""Bundle @modelcontextprotocol/ext-apps app-with-deps.js into ui/app.html."""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent
TEMPLATE = ROOT / "ui" / "app.template.html"
OUT_HTML = ROOT / "ui" / "app.html"

sdk_path = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "ui" / "vendor" / "app-with-deps.js"
sdk_raw = sdk_path.read_text(encoding="utf-8")
export_idx = sdk_raw.rfind("export{")
assert export_idx > 0, f"Could not find trailing export{{...}} in {sdk_path}"
sdk_body = sdk_raw[:export_idx]
assert "</script" not in sdk_body.lower(), "Unexpected </script in SDK bundle"

sdk_bridge = """
const { App, applyDocumentTheme, applyHostStyleVariables, applyHostFonts } = {
  App: A2,
  applyDocumentTheme: IV,
  applyHostStyleVariables: wV,
  applyHostFonts: TV,
};
"""

tpl = TEMPLATE.read_text(encoding="utf-8")
out = tpl.replace("__SDK_BUNDLE__", sdk_body).replace("__SDK_BRIDGE__", sdk_bridge)
OUT_HTML.write_text(out, encoding="utf-8")
print(f"Built {OUT_HTML} ({len(out.encode('utf-8'))} bytes)")
