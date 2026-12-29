"""Offline regression checks for the documented AI quick start."""
from pathlib import Path
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]


def plan(*args, success=True):
    cmd = [sys.executable, "-X", "utf8", str(root / "tools/port-plan.py"), *args]
    result = subprocess.run(cmd, capture_output=True, encoding="utf-8")
    if (result.returncode == 0) != success:
        raise SystemExit(result.stderr or "Unexpected port-plan result")
    return result.stdout


for methods, expected in [
    (["wireless", "wifi_power", "wifi_radios"], ["wifi", "wifi_power", "wifi_radio"]),
    (["aggregation", "multiwan"], ["aggregation", "multiwan"]),
    (["hardware_status", "hardware_save", "usb_tether"], ["usb_tether"]),
]:
    text = plan(*methods)
    for name in methods + ["config_submit", "config_status"] + ["config_submit/" + k for k in expected]:
        if text.count("| `" + name + "` |") != 1:
            raise SystemExit("Missing or duplicate method: " + name)
    if "未验证" not in text or "payload" in text:
        raise SystemExit("Check evidence defaults and sample redaction")

for argv, path in [([], "adapters/device.json"), (["--swrt"], "adapters/swrt/device.json")]:
    record = plan("hardware_status", *argv)
    if path not in record or "SHA-256" not in record:
        raise SystemExit("Missing device policy evidence")

with tempfile.TemporaryDirectory() as tmp:
    stage = Path(tmp)/"stage"
    acl = stage/"usr/share/rpcd/acl.d/sios.json"
    acl.parent.mkdir(parents=True)
    acl.write_text('{"test":{"read":{"ubus":{"sios":["overview","capabilities","logout","wireless"]}}}}')
    text = plan("--from-stage",stage)
    assert "test/read" in text and "暂存未注册" in text
    plan("--swrt","--from-stage",stage,success=False)
    path = Path(tmp) / "review.md"
    plan("unknown_method_for_test", "--output", path, success=False)
    if path.exists():
        raise SystemExit("Unrecognized method wrote a file")
    plan("aggregation", "--output", path)
    before = path.read_bytes()
    plan("wireless", "--output", path, success=False)
    if path.read_bytes() != before:
        raise SystemExit("Existing record overwritten")
print("PASS AI checklist, dependencies, unknown methods and file preservation")
