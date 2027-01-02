"""Pinned inputs shared by preflight and image assembly."""
BASES = {
    "squashfs": "203e22032d3963c267514d5110bf55fb8d21703bce1db36f0d93fde8a2d4096b",
    "ext4": "16f87617a07c70eade7164503bf036748227e97c05650ada6897ab795a513417",
}
QMI_THREAD = "845ecaebf9dbb796147d38f9536c5332e9b1f0f47b59c8331c08ee678c4b848f"


def firmware_version():
    """Use the same version as the Sios overview and OTA client."""
    from pathlib import Path
    import re
    import tomllib
    root = Path(__file__).resolve().parents[2]
    version = tomllib.loads((root / 'Cargo.toml').read_text())['package']['version']
    if not re.fullmatch(r'[1-9][0-9]*\.[0-9]+\.[0-9]+', version):
        raise ValueError('The installed OTA client requires a numeric major.minor.patch')
    return version


if __name__ == '__main__':
    print(firmware_version())
