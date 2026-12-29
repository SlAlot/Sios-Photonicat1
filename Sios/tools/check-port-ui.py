"""Run the SWRT browser suite on a staged overlay or a copy of its www-sios folder."""
import argparse
import os
from pathlib import Path
import subprocess
import sys

cli = argparse.ArgumentParser(description=__doc__)
cli.add_argument("path", type=Path)
args = cli.parse_args()
web = args.path.resolve()
if (web / "www-sios").is_dir():
    web /= "www-sios"
if not __debug__ or os.environ.get("PYTHONOPTIMIZE"):
    cli.error("Enable Python assertions before testing")
if not (web / "index.html").is_file() or not list(web.glob("modules-*/app.js")):
    cli.error("Expected a staged www-sios with versioned modules")
env = dict(os.environ, SWRT_WEB=str(web), PYTHONUTF8="1")
tools = Path(__file__).resolve().parent
for test in ("battery-ui", "swrt-ui", "swrt-uplink", "swrt-wifi", "aggregation-ui", "scheduling-ui", "module-refresh"):
    print("Running", test, "on", web, flush=True)
    argv = [str(web)] if test == "module-refresh" else []
    subprocess.run([sys.executable, "-u", str(tools / ("check-" + test + ".py")), *argv],
                   env=env, check=True)
print("PASS staged interface, simulated data only")
