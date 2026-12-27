"""Compare API and navigation names with a caller-supplied local reference. No writes."""
import argparse
import json
from pathlib import Path
import re

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('catalog', type=Path, help='Reference API JSONL')
parser.add_argument('web', type=Path, help='Reference web root with navigation.js')
args = parser.parse_args()


def index(path):
    return {row['method']: row for row in map(json.loads, path.read_text(encoding='utf-8').splitlines())}


def routes(directory):
    return set(re.findall(r"'([a-z0-9_-]+/[a-z0-9_/-]+)': \[",
                          (directory / 'navigation.js').read_text(encoding='utf-8')))


before, current = index(args.catalog), index(root / 'api/v1.jsonl')
aliases = {'sios_air6_hardware.status': 'hardware_status', 'sios_air6_hardware.save': 'hardware_save'}
issues = []
for name, row in before.items():
    other = current.get(aliases.get(name, name))
    if not other:
        issues.append(name)
        continue
    if name in aliases:
        continue  # Board-specific hardware payloads need a separate translation.
    for key in ('args', 'acl', 'mode'):
        if key in row:
            if isinstance(row[key], dict):
                if not row[key].items() <= other.get(key, {}).items():
                    issues.append((name, key))
            elif row[key] != other.get(key):
                issues.append((name, key))
screens = routes(args.web)
if not screens or not before:
    raise SystemExit('Missing reference routes or catalog')
issues.extend(sorted(screens - routes(root / 'web')))
source = '\n'.join(p.read_text(encoding='utf-8') for p in args.web.glob('*.js'))
nested = set(re.findall(r"(panelRead|runPanel|panelControl)\('([a-z_]+)'", source))
for caller, name in nested:
    key = 'panel_read' if caller == 'panelRead' else 'panel_control'
    if name not in current[key]['rules']['operations']:
        issues.append((key, name))
for name in set(re.findall(r"(?:call|configure)\('([a-z_]+)'", source)):
    name = name.removeprefix('air6_').removeprefix('mtk_')
    if name not in current and 'config_submit/' + name not in current:
        issues.append(name)
cgi = {p.name for p in (args.web / 'cgi-bin').glob('sios-*')}
issues.extend(sorted(name for name in cgi if '/cgi-bin/' + name not in current))
if issues:
    raise SystemExit(f'Review unmatched reference entries: {issues}')
print(f'{len(before)} catalog entries, {len(screens)} screen paths, {len(nested)} panel calls, {len(cgi)} CGI names matched (static only)')
