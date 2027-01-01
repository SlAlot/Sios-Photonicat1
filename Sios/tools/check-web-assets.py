"""Check the built-in dashboard only. Provider web roots may have other entry points."""
import re
from pathlib import Path

web = Path(__file__).resolve().parents[1] / "web"
assets = {p.name for p in web.iterdir() if p.suffix in {".js", ".css"}}
pending = ["index.html"]
seen = set()
while pending:
    name = pending.pop()
    if name in seen:
        continue
    seen.add(name)
    source = (web / name).read_text(encoding="utf-8")
    pending.extend(assets.intersection(re.findall(r"[\w.-]+\.(?:js|css)\b", source)))
    for target in re.findall(r"""(?:from\s*|import\s*\(?\s*)['"]\./([\w.-]+\.js)['"]""", source):
        if target not in assets:
            raise SystemExit(f"{name} imports missing module {target}")
if assets - seen:
    raise SystemExit(f"Review unreferenced dashboard assets: {sorted(assets-seen)}")
print(f"PASS dashboard references ({len(assets)} scripts and styles)")
