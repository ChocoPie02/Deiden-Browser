#!/usr/bin/env python3
"""Rebrand Donut Browser -> Deiden Browser.

Rules:
  1. Replace fully-qualified user-facing phrases everywhere (safe, no collisions
     with identifiers because identifiers don't contain spaces).
  2. Bundle id / dns-style strings: com.donutbrowser -> com.deiden.browser,
     donutbrowser.com -> deiden.example.
  3. Standalone `Donut` / `donut` (as a whole word) ONLY in text-ish files
     (markdown, html, desktop, plist, metainfo xml, appdata, snap yaml,
     i18n VALUES). Source files are left alone to preserve identifiers.
  4. Dashed cli name donut-browser -> deiden-browser.
"""
from __future__ import annotations

import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent

SKIP_DIRS = {
    ".git", "node_modules", "dist", "target", ".turbo", ".next",
    "public", "assets", "icons",  # binary / images we handle separately
    ".husky", ".vscode", ".github",
}

# Files to skip entirely by relative path.
SKIP_PATHS = {
    "LICENSE", "CONTRIBUTOR_LICENSE_AGREEMENT.md", "CODE_OF_CONDUCT.md",
    "SECURITY.md",
    "pnpm-lock.yaml", "src-tauri/Cargo.lock", "deiden-sync/Cargo.lock",
    ".rebrand.py",
}

# Exact-phrase replacements applied to EVERY processed file.
PHRASES = [
    ("Donut Browser", "Deiden Browser"),
    ("donutbrowser.com", "deiden.example"),
    ("com.donutbrowser", "com.deiden.browser"),
    ("donut-browser", "deiden-browser"),
    ("DonutBrowser", "DeidenBrowser"),  # appdata metainfo stems like com.donutbrowser.DonutBrowser
    ("Donut browser", "Deiden browser"),
]

# Files where standalone `Donut` / `donut` (whole-word) are user-facing text.
TEXT_SUFFIXES = {".md", ".html", ".desktop", ".plist", ".xml",
                 ".metainfo", ".appdata", ".yaml", ".yml", ".nsh",
                 ".manifest", ".rc", ".rst", ".txt"}

# Source extensions: PHRASES only, no standalone-Donut replacement.
SOURCE_SUFFIXES = {".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs",
                   ".cjs", ".toml", ".json", ".nix", ".sh", ".py"}

WORD_DONUT_UPPER = re.compile(r"(?<![A-Za-z0-9_])Donut(?![A-Za-z0-9_])")
WORD_DONUT_LOWER = re.compile(r"(?<![A-Za-z0-9_])donut(?![A-Za-z0-9_])")


def should_skip(path: Path) -> bool:
    rel = path.relative_to(ROOT).as_posix()
    if rel in SKIP_PATHS:
        return True
    parts = set(path.parts)
    return bool(parts & SKIP_DIRS)


def is_binary(data: bytes) -> bool:
    return b"\x00" in data[:4096]


def apply_phrases(text: str) -> str:
    for a, b in PHRASES:
        text = text.replace(a, b)
    return text


def rebrand_source(text: str) -> str:
    return apply_phrases(text)


def rebrand_text(text: str) -> str:
    text = apply_phrases(text)
    text = WORD_DONUT_UPPER.sub("Deiden", text)
    text = WORD_DONUT_LOWER.sub("deiden", text)
    return text


def rebrand_i18n_values(data):
    """Recursively replace standalone Donut in dict VALUES, keep keys."""
    if isinstance(data, dict):
        return {k: rebrand_i18n_values(v) for k, v in data.items()}
    if isinstance(data, list):
        return [rebrand_i18n_values(v) for v in data]
    if isinstance(data, str):
        s = apply_phrases(data)
        s = WORD_DONUT_UPPER.sub("Deiden", s)
        s = WORD_DONUT_LOWER.sub("deiden", s)
        return s
    return data


changed = 0
scanned = 0
for p in ROOT.rglob("*"):
    if not p.is_file():
        continue
    if should_skip(p):
        continue
    try:
        raw = p.read_bytes()
    except Exception:
        continue
    if is_binary(raw):
        continue
    scanned += 1
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        continue

    suffix = p.suffix.lower()
    rel = p.relative_to(ROOT).as_posix()

    original = text
    if rel.startswith("src/i18n/locales/") and suffix == ".json":
        try:
            data = json.loads(text)
            data = rebrand_i18n_values(data)
            text = json.dumps(data, ensure_ascii=False, indent=2) + "\n"
        except json.JSONDecodeError:
            text = rebrand_source(text)
    elif suffix in SOURCE_SUFFIXES:
        text = rebrand_source(text)
    elif suffix in TEXT_SUFFIXES or p.name in {"donutbrowser.desktop", "Info.plist"}:
        text = rebrand_text(text)
    else:
        text = rebrand_source(text)

    if text != original:
        p.write_bytes(text.encode("utf-8"))
        changed += 1

print(f"scanned={scanned} changed={changed}")

# Rename any file whose NAME contains the brand (e.g. donutbrowser.desktop)
renames = []
for p in list(ROOT.rglob("*")):
    if not p.exists() or should_skip(p):
        continue
    name = p.name
    new = name
    for a, b in [("donutbrowser", "deidenbrowser"),
                 ("DonutBrowser", "DeidenBrowser"),
                 ("Donut_", "Deiden_"),
                 ("Donut-", "Deiden-")]:
        new = new.replace(a, b)
    if new != name:
        target = p.with_name(new)
        if not target.exists():
            p.rename(target)
            renames.append((p.name, new))
print(f"renamed={len(renames)}")
for a, b in renames[:30]:
    print(f"  {a} -> {b}")
