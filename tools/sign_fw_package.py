"""Signed firmware package v1 for Blue Pill (F103), Black Pill (F411) and NUCLEO-H743ZI2.

One signer for all studios (Pill Studio, H7 Studio). The same file lives in Pill-Studio, F103C8T,
F411CE and H7-Studio: carry every change to all of them.

    python tools/sign_fw_package.py --target f411 --elf build/superloop/primGPT_F411.elf \
        --private-key /outside/git/signer.pem --security-counter 1 --out /tmp/pkg

    python tools/sign_fw_package.py --target h743 --variant rust-async --version 0.1.0-rust-async \
        --elf rust/async/target/thumbv7em-none-eabihf/release/ugctl-async --private-key ... --out ...

The package is exactly manifest.json, manifest.sig (raw r||s, ECDSA P-256 over the exact JSON bytes)
and firmware.bin (contiguous Flash image from 0x08000000, gaps between PT_LOAD filled with 0xFF).
The commit is taken from the Git checkout that holds the ELF (or --repo); it must be clean.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess

MAX_ELF = 32 * 1024 * 1024
BASE = 0x08000000

# id, Flash size, RAM ranges (start, end), exact MSP (None = any 8-aligned top inside RAM),
# hard-float required, allowed variants (first is default)
TARGETS = {
    "f103": dict(id="stm32f103c8t6", size=64 * 1024, ram=[(0x20000000, 0x20005000)], sp=0x20005000,
                 hard_float=False, variants=["superloop"]),
    "f411": dict(id="stm32f411ceu6", size=512 * 1024, ram=[(0x20000000, 0x20020000)], sp=0x20020000,
                 hard_float=True, variants=["superloop"]),
    "h743": dict(id="stm32h743zi", size=2 * 1024 * 1024, sp=None, hard_float=True,
                 ram=[(0x00000000, 0x00010000), (0x20000000, 0x20020000), (0x24000000, 0x24080000),
                      (0x30000000, 0x30048000), (0x38000000, 0x38010000)],
                 variants=["c", "rust-superloop", "rust-async"]),
    # NUCLEO-F767ZI, training board of H7 Studio: ITCM 16 KB, DTCM + SRAM1 + SRAM2 = 512 KB
    "f767": dict(id="stm32f767zi", size=2 * 1024 * 1024, sp=None, hard_float=True,
                 ram=[(0x00000000, 0x00004000), (0x20000000, 0x20080000)],
                 variants=["c", "rust-superloop", "rust-async"]),
}


def extract_elf(data, t):
    """Loadable Flash bytes of an ARM ELF, checked against the target's memory map."""
    size = t["size"]
    if not 52 <= len(data) <= MAX_ELF or data[:7] != b"\x7fELF\x01\x01\x01":
        raise ValueError("expected ELF32 little-endian v1")
    typ, machine, ver, entry, off, _, flags, ehsize, entsize, count, *_ = struct.unpack_from("<HHIIIIIHHHHHH", data, 16)
    if (typ, machine, ver, ehsize, entsize) != (2, 40, 1, 52, 32) or flags >> 24 != 5:
        raise ValueError("expected ARM EABI5 executable")
    if t["hard_float"] and flags & 0x600 != 0x400:
        raise ValueError(f"expected a hard-float executable for {t['id']}")
    if not t["hard_float"] and flags & 0x400:
        raise ValueError(f"hard-float ELF cannot run on {t['id']}")
    if off < ehsize or not 1 <= count <= 64 or off + count * entsize > len(data):
        raise ValueError("invalid program header table")
    in_ram = lambda a, n: any(lo <= a and a + n <= hi for lo, hi in t["ram"])
    ranges = []
    for i in range(count):
        p_type, offset, vaddr, paddr, filesz, memsz, pflags, _ = struct.unpack_from("<8I", data, off + i * entsize)
        if p_type != 1:
            continue
        if filesz > memsz or offset > len(data) or filesz > len(data) - offset:
            raise ValueError("invalid PT_LOAD size/offset")
        if not filesz:
            continue  # RAM-only .bss/noinit/stack
        if paddr < BASE or paddr + filesz > BASE + size:
            raise ValueError(f"file-backed PT_LOAD outside {t['id']} flash")
        if not BASE <= vaddr < BASE + size and not in_ram(vaddr, memsz):
            raise ValueError("unexpected flash/RAM virtual address")
        if BASE <= vaddr < BASE + size and (vaddr != paddr or vaddr + memsz > BASE + size):
            raise ValueError("invalid flash mapping")
        ranges.append((paddr, paddr + filesz, offset, pflags))
    ranges.sort()
    if not ranges or ranges[0][0] != BASE or ranges[0][1] < BASE + 8:
        raise ValueError("missing vector table")
    image = bytearray(b"\xff" * (ranges[-1][1] - BASE))
    previous = BASE
    for start, end, offset, _ in ranges:
        if start < previous:
            raise ValueError("overlapping physical PT_LOAD ranges")
        image[start - BASE:end - BASE] = data[offset:offset + end - start]
        previous = end
    sp, reset = struct.unpack_from("<II", image)
    pc = reset & ~1
    sp_ok = sp == t["sp"] if t["sp"] is not None else (sp % 8 == 0 and any(lo < sp <= hi for lo, hi in t["ram"]))
    # A smaller board's stack pointer also lies inside a bigger RAM: the exact top is required where known.
    if not (sp_ok and reset & 1 and BASE + 8 <= pc and pc + 2 <= BASE + len(image)
            and (reset == entry or entry & ~1 == pc)):
        raise ValueError(f"invalid {t['id']} Cortex-M vector table")
    return bytes(image)


def superloop_version(image):
    versions = re.findall(rb"(?<![ -~])([A-Za-z0-9][A-Za-z0-9._+-]{0,79}) [A-Z][a-z]{2} [ 0-9][0-9] [0-9]{4} "
                          rb"[0-9]{2}:[0-9]{2}:[0-9]{2} superloop\x00", image)
    if len(versions) != 1:
        raise ValueError("expected exactly one build/version banner with superloop suffix")
    return versions[0].decode("ascii")


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args], text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", required=True, choices=sorted(TARGETS))
    parser.add_argument("--elf", required=True, type=Path)
    parser.add_argument("--private-key", required=True, type=Path)
    parser.add_argument("--security-counter", required=True, type=int)
    parser.add_argument("--out", required=True, type=Path, help="new package directory (must not exist)")
    parser.add_argument("--variant", help="build variant (Pill boards: superloop; H743: c, rust-superloop, rust-async)")
    parser.add_argument("--version", help="version string inside the image (Superloop: read from the banner)")
    parser.add_argument("--repo", type=Path, help="Git checkout the ELF was built from (default: the one holding the ELF)")
    args = parser.parse_args()
    t = TARGETS[args.target]
    variant = args.variant or (t["variants"][0] if len(t["variants"]) == 1 else None)
    if variant not in t["variants"]:
        parser.error(f"--variant must be one of: {', '.join(t['variants'])}")
    if not 0 <= args.security_counter <= 0xffffffff:
        parser.error("security counter must be a u32")
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec, utils

    key_path = args.private_key.resolve(strict=True)
    in_repo = subprocess.run(["git", "-C", str(key_path.parent), "rev-parse", "--is-inside-work-tree"],
                             capture_output=True, check=False)
    if in_repo.returncode == 0:
        parser.error("use a signing key outside every Git repository")
    key = serialization.load_pem_private_key(key_path.read_bytes(), password=None)
    if not isinstance(key, ec.EllipticCurvePrivateKey) or not isinstance(key.curve, ec.SECP256R1):
        parser.error("use an ECDSA P-256 private key")
    elf = args.elf.resolve(strict=True)
    if elf.stat().st_size > MAX_ELF:
        parser.error("ELF too large")
    image = extract_elf(elf.read_bytes(), t)
    if variant == "superloop":
        version = superloop_version(image)
        if args.version and args.version != version:
            parser.error(f"--version {args.version} differs from the image banner {version}")
    else:
        version = args.version or parser.error("--version is required for this variant")
        if not re.fullmatch(r"[A-Za-z0-9._+-]{1,80}", version):
            parser.error("version: 1..80 of A-Z a-z 0-9 . _ + -")
        if version.encode() not in image:
            parser.error(f"version string {version!r} not found in the image")
    repo = Path(git(args.repo or elf.parent, "rev-parse", "--show-toplevel"))
    if git(repo, "status", "--porcelain", "--untracked-files=no"):
        parser.error(f"build from a clean checkout before signing ({repo} has changes)")
    commit = git(repo, "rev-parse", "HEAD")
    if not re.fullmatch("[0-9a-f]{40}", commit):
        parser.error("expected a full Git SHA-1")
    public = key.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
    digest = lambda d: hashlib.sha256(d).hexdigest()
    manifest = dict(schema=1, target=t["id"], variant=variant, version=version,
                    git_commit=commit, security_counter=args.security_counter, key_id=digest(public),
                    flash_base=BASE, image_size=len(image), image_sha256=digest(image), flash_size=t["size"])
    raw = (json.dumps(manifest, sort_keys=True, separators=(",", ":"), ensure_ascii=True) + "\n").encode("ascii")
    der_sig = key.sign(raw, ec.ECDSA(hashes.SHA256()))
    key.public_key().verify(der_sig, raw, ec.ECDSA(hashes.SHA256()))
    r, s = utils.decode_dss_signature(der_sig)
    signature = r.to_bytes(32, "big") + s.to_bytes(32, "big")
    args.out.mkdir()
    for name, content in [("firmware.bin", image), ("manifest.sig", signature), ("manifest.json", raw)]:
        with (args.out / name).open("xb") as f:
            f.write(content)
    print(f"{t['id']} {variant} {version} {len(image)} bytes SHA256={digest(image)} key_id={digest(public)} commit={commit}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Cannot sign: {error}") from None
