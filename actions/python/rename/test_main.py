"""Behaviour tests for the rename Action."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("main.py")


def write_album(root: Path, tracks: list[tuple[str, int, str]]) -> None:
    """Write one album lock and the files its tracks point at."""
    lock = {
        "album": {
            "id": "album-1",
            "nodes": {"track": []},
            "objects": {"info": {"total_discs": 1}},
        }
    }
    for rel_path, track_number, title in tracks:
        path = root / rel_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"data:{rel_path}", encoding="utf-8")
        lock["album"]["nodes"]["track"].append(
            {
                "location": {"path": rel_path},
                "tags": {
                    "tracknumber": track_number,
                    "discnumber": 1,
                    "title": title,
                },
            }
        )
    (root / "album.lock.json").write_text(json.dumps(lock), encoding="utf-8")


def run_rename(root: Path) -> subprocess.CompletedProcess[str]:
    """Run the rename Action on one album directory without a server."""
    return subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--path",
            str(root),
            "-y",
            "--server-url",
            "",
        ],
        capture_output=True,
        text=True,
        check=False,
    )


def temp_files(root: Path) -> list[Path]:
    """Every temporary file the rename Action left behind."""
    return [path for path in root.rglob("*") if ".tmp_rename_" in path.name]


class RenameActionTests(unittest.TestCase):
    def test_normal_rename_moves_files(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", 1, "Song")])

            result = run_rename(root)

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse((root / "a.flac").exists())
            self.assertEqual(
                (root / "01 - Song.flac").read_text(encoding="utf-8"),
                "data:a.flac",
            )

    def test_duplicate_destinations_fail_before_any_move(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", 1, "Same"), ("b.flac", 1, "Same")])

            result = run_rename(root)

            self.assertNotEqual(result.returncode, 0)
            self.assertEqual((root / "a.flac").read_text(encoding="utf-8"), "data:a.flac")
            self.assertEqual((root / "b.flac").read_text(encoding="utf-8"), "data:b.flac")
            self.assertFalse((root / "01 - Same.flac").exists())
            self.assertEqual(temp_files(root), [])

    def test_existing_destination_fails_before_any_move(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("01 - Original.flac", 1, "Title")])
            existing = root / "01 - Title.flac"
            existing.write_text("keep me", encoding="utf-8")

            result = run_rename(root)

            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(
                (root / "01 - Original.flac").read_text(encoding="utf-8"),
                "data:01 - Original.flac",
            )
            self.assertEqual(existing.read_text(encoding="utf-8"), "keep me")
            self.assertEqual(temp_files(root), [])

    def test_partial_rename_failure_restores_earlier_files(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("d1/a.flac", 1, "One"), ("d2/b.flac", 2, "Two")])
            blocked = root / "d2"
            os.chmod(blocked, 0o500)
            try:
                result = run_rename(root)
            finally:
                os.chmod(blocked, 0o700)

            self.assertNotEqual(result.returncode, 0)
            self.assertEqual((root / "d1/a.flac").read_text(encoding="utf-8"), "data:d1/a.flac")
            self.assertEqual((root / "d2/b.flac").read_text(encoding="utf-8"), "data:d2/b.flac")
            self.assertEqual(temp_files(root), [])


if __name__ == "__main__":
    unittest.main()
