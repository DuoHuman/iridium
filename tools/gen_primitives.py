#!/usr/bin/env python3
"""Generate DH Vibe sound primitives via the ElevenLabs Sound Effects API.

spec://vibe#elevenlabs

Usage:
  python tools/gen_primitives.py --dry-run                 # show plan + seconds
  python tools/gen_primitives.py --only rain_light,wolf_howl --max-variants 1
  python tools/gen_primitives.py                           # everything missing

API key: env ELEVENLABS_API_KEY, or a line ELEVENLABS_API_KEY=... in dh-vibe/.env
(.env is gitignored). The key is never written anywhere.
Per-variant prompts: optional `variant_prompts = ["", "", "..."]` in a primitive
(entry i-1 for variant i; empty/missing entries fall back to `prompt`).
Stdlib only (Python 3.11+).
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import sys
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "assets" / "primitives.toml"
OUT_DIR = ROOT / "assets" / "sounds"
API = "https://api.elevenlabs.io/v1"
CREDITS_PER_S = 10  # eleven_text_to_sound_v3, measured on the pilot (290 credits / 29 s)


def load_key() -> str:
    key = os.environ.get("ELEVENLABS_API_KEY", "").strip()
    env = ROOT / ".env"
    if not key and env.exists():
        for line in env.read_text(encoding="utf-8").splitlines():
            if line.strip().startswith("ELEVENLABS_API_KEY="):
                key = line.split("=", 1)[1].strip().strip('"')
    if not key:
        sys.exit("ELEVENLABS_API_KEY is not set (env or dh-vibe/.env)")
    return key


def credits_used(key: str) -> int | None:
    req = urllib.request.Request(f"{API}/user/subscription", headers={"xi-api-key": key})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return int(json.load(r).get("character_count"))
    except (urllib.error.URLError, ValueError, TypeError):
        return None


def generate(key: str, body: dict, output_format: str) -> bytes:
    url = f"{API}/sound-generation?" + urllib.parse.urlencode({"output_format": output_format})
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode(),
        headers={"xi-api-key": key, "Content-Type": "application/json", "Accept": "audio/mpeg"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=180) as r:
            return r.read()
    except urllib.error.HTTPError as e:
        detail = e.read().decode("utf-8", "replace")[:500]
        raise RuntimeError(f"HTTP {e.code}: {detail}") from None


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", help="comma-separated primitive ids")
    ap.add_argument("--max-variants", type=int, default=0, help="cap variants per primitive")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--force", action="store_true", help="regenerate existing files")
    args = ap.parse_args()

    manifest = tomllib.loads(MANIFEST.read_text(encoding="utf-8"))
    d = manifest.get("defaults", {})
    only = set(args.only.split(",")) if args.only else None
    prims = [p for p in manifest["primitive"] if only is None or p["id"] in only]
    if only and (missing := only - {p["id"] for p in prims}):
        sys.exit(f"unknown ids: {', '.join(sorted(missing))}")

    jobs = []
    for p in prims:
        n = p.get("variants", 1)
        if args.max_variants:
            n = min(n, args.max_variants)
        for i in range(1, n + 1):
            out = OUT_DIR / f"{p['id']}_{i}.mp3"
            if out.exists() and not args.force:
                continue
            jobs.append((p, i, out))

    total_s = sum(float(p["duration_s"]) for p, _, _ in jobs)
    # measured 2026-11-27: eleven_text_to_sound_v3 ≈ 10 credits per second of audio
    print(f"{len(jobs)} files, {total_s:.1f} s of audio (~{total_s*CREDITS_PER_S:.0f} credits est.)")
    for p, i, out in jobs:
        print(f"  {out.name:28} {p['kind']:5} {p['duration_s']:>5}s")
    if args.dry_run or not jobs:
        return 0

    key = load_key()
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    before = credits_used(key)
    failed = 0
    for p, i, out in jobs:
        # optional per-variant prompt (variant_prompts[i-1]; "" or missing → prompt)
        vp = p.get("variant_prompts", [])
        text = vp[i - 1] if i - 1 < len(vp) and vp[i - 1] else p["prompt"]
        body = {
            "text": text,
            "duration_seconds": float(p["duration_s"]),
            "prompt_influence": float(p.get("prompt_influence", d.get("prompt_influence", 0.3))),
            "loop": p["kind"] == "bed",
            "model_id": p.get("model_id", d.get("model_id", "eleven_text_to_sound_v3")),
        }
        fmt = p.get("output_format", d.get("output_format", "mp3_44100_128"))
        print(f"-> {out.name} ...", end=" ", flush=True)
        try:
            audio = generate(key, body, fmt)
        except RuntimeError as e:
            failed += 1
            print(f"FAILED {e}")
            continue
        out.write_bytes(audio)
        meta = {**body, "id": p["id"], "variant": i, "category": p["category"],
                "kind": p["kind"], "output_format": fmt,
                "generated_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")}
        out.with_suffix(".json").write_text(json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
        print(f"ok ({len(audio)//1024} KiB)")

    after = credits_used(key)
    if before is not None and after is not None:
        print(f"credits used: {after - before} (for {total_s:.1f} s)")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
