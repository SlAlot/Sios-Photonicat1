"""Generate a feature checklist from exact catalog rows. No target access or writes."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
cli = argparse.ArgumentParser(description=__doc__)
cli.add_argument("methods", nargs="*", help="Exact methods, including direct writes when applicable")
cli.add_argument("--output", type=Path, help="Create a new Markdown file, never overwrite")
cli.add_argument("--swrt", action="store_true", help="Use the SWRT board policy")
cli.add_argument("--from-stage", type=Path, help="Inventory RPCs from an already verified staged ACL")
cli.add_argument("--inventory", type=Path, help="New JSON evidence template")
args = cli.parse_args()
if not args.methods and not args.from_stage:
    cli.error("Give exact methods or --from-stage")
# The standard UI reads these methods before and after a transaction.
from port_evidence import native_sources
roles = {}
kind_sources = native_sources(root)
if args.from_stage:
    stage = args.from_stage
    if (stage/"etc/init.d/sios-ports").is_file() != args.swrt:
        cli.error("Profile mismatch. Use --swrt only with a SWRT stage")
    acl = json.loads((stage/"usr/share/rpcd/acl.d/sios.json").read_text())
    for role, group in acl.items():
        for level in ("read","write"):
            for method in group.get(level,{}).get("ubus",{}).get("sios",[]):
                roles.setdefault(method, []).append(f"{role}/{level}")
    if not {"overview","capabilities","logout"} <= roles.keys():
        cli.error("Incomplete staged ACL")
    if not args.methods:
        args.methods = sorted(roles)
    if args.swrt:
        kind_sources = json.loads(subprocess.check_output(
            ["cargo","run","--quiet","--locked","--features","swrt","--bin","sios","--","port-kinds"],
            cwd=root))
        if not kind_sources or "ok" in kind_sources:
            cli.error("Unable to read SWRT transaction mapping")
    else:
        provider=json.loads((root/"adapters/provider.json").read_text())
        if "config_submit" in provider.get("methods", []):
            kind_sources={k:kind_sources[k] for k in provider.get("kinds", [])}
    if "config_submit" in roles:
        for kind, source in kind_sources.items():
            if source in args.methods:
                args.methods.append("config_submit/"+kind)
policy_path = "adapters/swrt/device.json" if args.swrt else "adapters/device.json"
raw = (root / policy_path).read_bytes()
policy_hash = hashlib.sha256(raw.replace(b"\r\n", b"\n")).hexdigest()



def exact(method):
    result = subprocess.run([sys.executable, "-X", "utf8", "tools/catalog.py", "--exact", method],
                            cwd=root, stdout=subprocess.PIPE, encoding="utf-8")
    if result.returncode:
        cli.error(f"Unknown or unreadable catalog row: {method}")
    row = json.loads(result.stdout)
    if row["method"] != method:
        cli.error("Catalog returned a different method")
    return row


def git(*argv):
    try:
        r = subprocess.run(["git", *argv], cwd=root, stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL)
        return r.stdout.decode("ascii", "replace").strip() if not r.returncode else None
    except FileNotFoundError:
        return None


rows = {}
queue = list(args.methods)
while queue:
    name = queue.pop(0)
    if name in rows:
        continue
    row = rows[name] = exact(name)
    rules = row.get("rules") or {}
    if rules.get("write"):
        queue.append(rules["write"])
    for block in (rules, row):
        queue.extend(block.get("requires") or [])

if args.inventory:
    from port_evidence import inventory
    with args.inventory.open("x",encoding="utf8") as out:
        json.dump(inventory(rows,roles,kind_sources,policy_hash),out,ensure_ascii=False,indent=2)
        out.write("\n")
status = git("status", "--porcelain")
work = "未知" if status is None else ("有改动" if status else "干净")
plan = [
    "# Sios 暂存验收记录" if args.from_stage else "# Sios 单项接入记录",
    "",
    "本地 HEAD 为 " + (git("rev-parse", "HEAD") or "未知") + "，工作区" + work + "。另行核对远端 main。",
    "目标型号、硬件版本、底包、架构、源码提交与恢复入口待填。默认仅离线，不授予写入权限。",
    "",
    f"设备声明 `{policy_path}`，LF 文本 SHA-256 为 `{policy_hash}`。",
    "逐项核对声明、暂存 ACL、账号能力与设备实测。关闭项测试菜单、直达链接和直接调用。不得把声明当作实测。",
    "",
    *(["下表角色仅代表暂存授权范围。事务 kind 继承入口的 ACL，实际还需验证 kind、读取权限与硬件。", ""] if args.from_stage else []),
    "## 精确接口",
    "",
    "| 方法 | 目录类型 | UI 或实现入口 | 实机能力、权限与缺失行为 |",
    "| --- | --- | --- | --- |",
]
for name, row in rows.items():
    sources = ["web/" + item for item in row.get("ui", [])]
    if row.get("source"):
        sources.append(row["source"])
    grant = ""
    if args.from_stage:
        grant = ", ".join(roles.get(name.split("/")[0], [])) or "暂存未注册"
        if name.startswith("config_submit/"):
            source = kind_sources.get(name.split("/")[1])
            grant += f" · 前置接口 `{source}`" if source in roles else " · 目标未注册或缺前置接口"
        grant += " · "
    plan.append(f"| `{name}` | {row.get('mode') or '待核对'} | {', '.join(sources) or '查调用方'} | {grant}未验证 |")
plan.extend([
    "",
    "只展开目录显式关联。补查直接写、子操作、配置权限、硬件所有者、字段单位和调用频率。",
    "通过 tools/catalog.py --exact 查询原始行。示例值不作为运行时默认值。",
    "",
    "## 验收与交付",
    "",
    "| 层级 | 状态 | 脱敏证据、预期和实测差异 |",
    "| --- | --- | --- |",
])
for step in ("无硬件、只读、越权、缺字段", "模拟事务、冲突、超时和回退", "暂存包、入口和旧缓存",
             "同版根目录、依赖及 match-stage 摘要", "明暗主题、读数过期与重新连接",
             "开关前后资源基线、负载、预算和恢复",
             "真机只读与其他业务基线", "已授权真机写入与独立回读", "恢复原配置与业务连续性"):
    plan.append(f"| {step} | 未验证 | 待填 |")
plan += ["", "回退步骤、未覆盖项、授权范围和交付位置待填。无关项注明原因。", ""]
text = "\n".join(plan)
if args.output:
    try:
        with args.output.open("x", encoding="utf-8") as f:
            f.write(text)
    except OSError as exc:
        cli.error(str(exc))
else:
    print(text, end="")
