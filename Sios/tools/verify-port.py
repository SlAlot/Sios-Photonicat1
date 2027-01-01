"""Offline Sios checks and staging. No firmware, router writes or publication."""
import argparse, json, os, subprocess, sys
from pathlib import Path

root=Path(__file__).resolve().parents[1]

cli=argparse.ArgumentParser(description=__doc__)
cli.add_argument("target",help="Installed Rust target triple")
cli.add_argument("output",type=Path,help="New staging directory")
cli.add_argument("--swrt",action="store_true")
cli.add_argument("--custom",action="store_true",help="Custom native adapter, skip stock checks")
cli.add_argument("--ui",action="store_true",help="Also run SWRT Playwright on staged assets")
cli.add_argument("--preflight",action="store_true",help="Check host prerequisites only, create no overlay")
cli.add_argument("--rootfs", type=Path, help="Audit a separate complete target root with --profile")
cli.add_argument("--profile", type=Path, help="Device profile for the rootfs audit")
args=cli.parse_args()
if bool(args.profile)!=bool(args.rootfs):
    cli.error("Supply --rootfs and --profile together")
if args.rootfs:
    args.profile=args.profile.resolve(strict=True)
    args.rootfs=args.rootfs.resolve(strict=True)
    if not args.profile.is_file() or not args.rootfs.is_dir():
        cli.error("Invalid profile file or target root")
    profile=json.loads(args.profile.read_text())
    if profile.get("swrt", False) != args.swrt:
        cli.error("Profile and --swrt disagree")
    cpu=args.target.split("-")[0]
    if cpu.startswith(("armv","arm","thumb")): cpu="arm"
    if cpu.startswith("riscv64"): cpu="riscv64"
    if profile.get("arch")!=cpu:
        cli.error("Profile and target architecture disagree")
args.output=args.output.absolute()
os.chdir(root)
if not __debug__:
    cli.error("Python assertions must be enabled")
provider=json.loads(Path("adapters/provider.json").read_text())
if args.output.exists() or args.output.is_symlink():
    cli.error("Use a new output path")
if args.swrt and (provider or args.custom):
    cli.error("SWRT requires the unmodified stock provider manifest")
if args.ui and not args.swrt:
    cli.error("This UI fixture requires --swrt")

from port_env import check_host
problems = check_host(args.target, args.swrt, args.ui)
if problems:
    cli.error("\n".join(problems))
if args.preflight:
    print("Host prerequisites found. Tests, firmware inputs and hardware remain unverified.")
    sys.exit(0)

def tool(name,*argv):
    subprocess.run([sys.executable,"tools/"+name+".py",*argv],check=True)

tool("test-port-evidence")
subprocess.run(["cargo","test","--locked","--manifest-path","tools/portctl/Cargo.toml"],check=True)
subprocess.run(["node","tools/test-scheduling.mjs"],check=True)
if args.rootfs:
    subprocess.run(["cargo","run","--locked","--manifest-path","tools/portctl/Cargo.toml","--","audit-port",args.profile,args.rootfs],check=True)
subprocess.run(["cargo","test","--locked"],check=True)
if not provider and not args.custom:
    tool("check")
    tool("check-provider")
    tool("check-web-assets")
    tool("check-port-plan")
if args.swrt:
    subprocess.run(["cargo","test","--locked","--features","swrt"],check=True)
    subprocess.run(["sh","tools/test-sim-token.sh"],check=True)
    for name in ("check-swrt","check-swrt-network","check-swrt-services"):
        tool(name)
    subprocess.run(["cargo","test","--locked","--manifest-path","companion/backend/Cargo.toml"],check=True)
tool("stage",args.target,args.output,*(["--swrt"] if args.swrt else []))
tool("check-profile",args.output,"--target",args.target)
if args.swrt:
    tool("check-swrt-stage",args.output,args.target)
    tool("test-native-platform")
    tool("test-client-services")
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        record = Path(tmp)/"review.md"
        tool("port-plan","--swrt","--from-stage",args.output,"--output",record,"--inventory",Path(tmp)/"review.json")
        inventory = record.read_text()
        kinds = json.loads(subprocess.check_output(["target/debug/sios","port-kinds"]))
        for kind,source in kinds.items():
            if inventory.count(f"| `config_submit/{kind}` |") != 1 or f"前置接口 `{source}`" not in inventory:
                sys.exit("Missing transaction or prerequisite in SWRT plan: "+kind)
        print("SWRT inventory checked:",len(kinds),"transaction kinds")
if args.rootfs:
    subprocess.run(["cargo","run","--locked","--manifest-path","tools/portctl/Cargo.toml","--","match-stage",args.output,args.rootfs],check=True)
if args.ui:
    os.environ["SWRT_WEB"]=str(args.output.resolve()/"www-sios")
    tool("check-port-ui",args.output)
    tool("test-sms-editor",args.output/"www-sios")
    tool("test-lock-plan",args.output/"www-sios")
    tool("test-lock-backup",args.output/"www-sios")
print("Verified offline staging only:",args.output)
