"""Local prerequisites only. Never install packages, contact a router or launch a managed profile."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


def check_host(target, swrt, ui):
    errors = []
    if not re.fullmatch(r'[a-z0-9_]+(-[a-z0-9_]+)+', target):
        return ['Invalid Rust target']
    if not sys.platform.startswith('linux') or sys.version_info < (3, 10):
        errors.append('Use Linux or WSL with Python 3.10+')
    if not __debug__ or os.getenv('PYTHONOPTIMIZE'):
        errors.append('Enable Python assertions and unset PYTHONOPTIMIZE')
    for tool in ['cargo', 'rustc', 'cc', 'sh', 'node', *(['jq'] if swrt else [])]:
        if not shutil.which(tool):
            errors.append(f'Missing {tool}. See docs/PORTING.md and source "$HOME/.cargo/env" for rustup')
    if shutil.which('rustc'):
        result = subprocess.run(['rustc','--print','target-libdir','--target',target],
                                text=True, capture_output=True)
        if result.returncode or not any(Path(result.stdout.strip()).glob('libstd-*.rlib')):
            errors.append('Install the target standard library with rustup target add '+target)
    if ui:
        try:
            from playwright.sync_api import sync_playwright
            with sync_playwright() as pw:
                browser = pw.chromium.launch(channel=os.getenv('SIOS_BROWSER'))
                browser.close()
        except Exception as error:
            errors.append(f'Playwright/Chromium unavailable ({type(error).__name__}). '
                          'Install Playwright and its browser or omit --ui and separately run '
                          'tools/check-port-ui.py on the staged www-sios (docs/SWRT.md).')
    return errors
