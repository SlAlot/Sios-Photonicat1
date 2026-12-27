"""Offline Sios checks and staging. No firmware, router writes or publication."""
import argparse, json, os, subprocess, sys
from pathlib import Path

root=Path(__file__).resolve().parents[1]
os.chdir(root)
cli=argparse.ArgumentParser(description=__doc__)
cli.add_argument("target",help="Installed Rust target triple")
cli.add_argument("output",type=Path,help="New staging directory")
cli.add_argument("--swrt",action="store_true")
cli.add_argument("--custom",action="store_true",help="Custom native adapter, skip stock checks")
cli.add_argument("--ui",action="store_true",help="Also run SWRT Playwright on staged assets")
args=cli.parse_args()
provider=json.loads(Path("adapters/provider.json").read_text())
if args.output.exists() or args.output.is_symlink():
    cli.error("Use a new output path")
if args.swrt and (provider or args.custom):
    cli.error("SWRT requires the unmodified stock provider manifest")
if args.ui and not args.swrt:
    cli.error("This UI fixture requires --swrt")

def tool(name,*argv):
    subprocess.run([sys.executable,"tools/"+name+".py",*argv],check=True)

subprocess.run(["cargo","test","--locked"],check=True)
if not provider and not args.custom:
    tool("check")
    tool("check-provider")
if args.swrt:
    subprocess.run(["cargo","test","--locked","--features","swrt"],check=True)
    for name in ("check-swrt","check-swrt-network","check-swrt-services"):
        tool(name)
    subprocess.run(["cargo","test","--locked","--manifest-path","companion/backend/Cargo.toml"],check=True)
tool("stage",args.target,args.output,*(["--swrt"] if args.swrt else []))
tool("check-profile",args.output)
if args.ui:
    os.environ["SWRT_WEB"]=str(args.output.resolve()/"www-sios")
    tool("check-battery-ui")
    tool("check-swrt-ui")
print("Verified offline staging only:",args.output)
