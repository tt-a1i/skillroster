#!/usr/bin/env python3
"""Measure SQLite high-water size for repeated Scan and Report in an isolated home."""
import argparse
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--scans", type=int, default=8)
    parser.add_argument("--skills", type=int, default=128)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="skillroster-storage-") as directory:
        root = Path(directory)
        home = root / "home"
        state = root / "state"
        names = [f"utility-{i:03d}" for i in range(args.skills)]
        for name in names:
            package = home / ".codex/skills" / name
            package.mkdir(parents=True)
            text = f"---\nname: {name}\ndescription: Fixture {name}\n---\n"
            (package / "SKILL.md").write_text(text + f"Instructions for {name}.\n" * 512)
        sessions = home / ".codex/sessions"
        sessions.mkdir()
        for i in range(8):
            # Tool output listing names gives only inferred exposure.
            listing = {"type": "function_call_output", "output": "SKILL.md " + " ".join(names)}
            (sessions / f"{i}.jsonl").write_text(json.dumps(listing) + "\n")
        command = [binary, "--home", home, "--state-dir", state, "--json"]
        for generation in range(1, args.scans + 1):
            for arguments in [["scan", "--summary"], ["report", "--summary"]]:
                output = subprocess.run(command + arguments, capture_output=True, text=True)
                if output.returncode:
                    raise RuntimeError(output.stdout or output.stderr)
            db = state / "skillroster.db"
            with sqlite3.connect(db) as con:
                pages = con.execute("PRAGMA page_count").fetchone()[0]
                free = con.execute("PRAGMA freelist_count").fetchone()[0]
                page_size = con.execute("PRAGMA page_size").fetchone()[0]
            con.close()
            print(json.dumps(dict(scan=generation, pages=pages, free_pages=free,
                                  bytes=pages * page_size)), flush=True)


if __name__ == "__main__":
    main()
