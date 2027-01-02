"""Behaviour tests for the rename Action."""

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parent.parent / "main.py"
sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent))
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import main as rename_main
from action_support import sanitize_filename
MISSING = object()


def write_album(root: Path, tracks, album_info=MISSING) -> None:
    """Write one album lock and the files its tracks point at."""
    lock = {
        "album": {
            "id": "album-1",
            "nodes": {"track": []},
        }
    }
    if album_info is MISSING:
        album_info = {"total_discs": 1}
    if album_info is not None:
        lock["album"]["info"] = album_info
    for rel_path, track_number, disc_number, title in tracks:
        path = root / rel_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"data:{rel_path}", encoding="utf-8")
        info = {}
        if track_number is not MISSING:
            info["tracknumber"] = track_number
        if disc_number is not MISSING:
            info["discnumber"] = disc_number
        tags = {}
        if title is not MISSING:
            tags["title"] = title
        lock["album"]["nodes"]["track"].append(
            {
                "location": {"path": str(path)},
                "info": info,
                "tags": tags,
            }
        )
    (root / "album.lock.json").write_text(json.dumps(lock), encoding="utf-8")


def run_rename(root: Path) -> subprocess.CompletedProcess[str]:
    """Run the rename Action on one album directory."""
    return subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--path",
            str(root),
            "-y",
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
        """One valid track info value builds the expected filename.

        This catches a regression in the basic rename path.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", 1, 1, "Song")])

            result = run_rename(root)

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse((root / "a.flac").exists())
            self.assertEqual(
                (root / "01 - Song.flac").read_text(encoding="utf-8"),
                "data:a.flac",
            )

    def test_absent_info_uses_default_numbers(self) -> None:
        """Missing info fields use track 0 and disc 1.

        This catches a missing default that drops the track or uses the
        wrong number.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(
                root,
                [("a.flac", MISSING, MISSING, "Song")],
                album_info={},
            )

            result = run_rename(root)

            self.assertEqual(result.returncode, 0, result.stdout)
            self.assertTrue((root / "00 - Song.flac").exists())

    def test_absent_disc_uses_one_when_album_has_two_discs(self) -> None:
        """A missing discnumber defaults to 1 on a multi-disc album.

        This catches a missing disc that falls into the zero default.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(
                root,
                [("a.flac", 1, MISSING, "Song")],
                album_info={"total_discs": 2},
            )

            result = run_rename(root)

            self.assertEqual(result.returncode, 0, result.stdout)
            self.assertTrue((root / "1.01 - Song.flac").exists())

    def test_digit_strings_and_integers_are_accepted(self) -> None:
        """Integer and ASCII digit string values follow the Info.number rule.

        This catches digit strings and multi-disc prefixes that do not
        format as numbers.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(
                root,
                [("a.flac", "007", 2, "Song")],
                album_info={"total_discs": "2"},
            )

            result = run_rename(root)

            self.assertEqual(result.returncode, 0, result.stdout)
            self.assertTrue((root / "2.07 - Song.flac").exists())

    def test_absent_title_uses_empty_text(self) -> None:
        """A missing tags.title becomes empty filename text.

        This catches a missing title that aborts the rename.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", 1, 1, MISSING)])

            result = run_rename(root)

            self.assertEqual(result.returncode, 0, result.stdout)
            self.assertTrue((root / "01 - .flac").exists())

    def test_invalid_track_info_fails_naming_field(self) -> None:
        """Bad track info values fail and name the track info field.

        This catches a wrong track or disc number that reaches a filename.
        """
        invalid_values = [-1, 1 << 63, [1], True, 1.0, "abc", "", None]
        for field in ("tracknumber", "discnumber"):
            for value in invalid_values:
                with tempfile.TemporaryDirectory() as temp:
                    root = Path(temp)
                    track_number = value if field == "tracknumber" else 1
                    disc_number = value if field == "discnumber" else 1
                    write_album(root, [("a.flac", track_number, disc_number, "Song")])

                    result = run_rename(root)

                    field_path = f"track.info.{field}"
                    self.assertNotEqual(result.returncode, 0, f"{field}={value!r}")
                    self.assertIn(field_path, result.stdout + result.stderr)
                    self.assertEqual(
                        (root / "a.flac").read_text(encoding="utf-8"),
                        "data:a.flac",
                    )

    def test_invalid_album_total_discs_fails_naming_field(self) -> None:
        """Bad album total_discs values fail and name album.info.total_discs.

        This catches conversion that guesses a default for an invalid value.
        """
        for value in [-1, 1 << 63, [1], True, 1.0, "2x", "", None]:
            with tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                write_album(
                    root,
                    [("a.flac", 1, 1, "Song")],
                    album_info={"total_discs": value},
                )

                result = run_rename(root)

                self.assertNotEqual(result.returncode, 0, f"total_discs={value!r}")
                self.assertIn(
                    "album.info.total_discs", result.stdout + result.stderr
                )
                self.assertTrue((root / "a.flac").exists())

    def test_non_scalar_title_fails_naming_field(self) -> None:
        """A list or other non-string title fails naming tags.title.

        This catches filename code that stringifies a bad title value.
        """
        for value in [["Song"], 7, True, None]:
            with tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                write_album(root, [("a.flac", 1, 1, value)])

                result = run_rename(root)

                self.assertNotEqual(result.returncode, 0, f"title={value!r}")
                self.assertIn("tags.title", result.stdout + result.stderr)
                self.assertTrue((root / "a.flac").exists())

    def test_duplicate_destinations_fail_before_any_move(self) -> None:
        """Two tracks with one destination fail before any move.

        This catches a partial rename that overwrites or collides.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(
                root,
                [("a.flac", 1, 1, "Same"), ("b.flac", 1, 1, "Same")],
            )

            result = run_rename(root)

            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(
                (root / "a.flac").read_text(encoding="utf-8"), "data:a.flac"
            )
            self.assertEqual(
                (root / "b.flac").read_text(encoding="utf-8"), "data:b.flac"
            )
            self.assertFalse((root / "01 - Same.flac").exists())
            self.assertEqual(temp_files(root), [])

    def test_existing_destination_fails_before_any_move(self) -> None:
        """An existing destination file stops the run before any move.

        This catches a rename that overwrites an existing file.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("01 - Original.flac", 1, 1, "Title")])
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

    def test_special_title_characters_use_the_shared_filename_rule(self) -> None:
        """A title with refused filename characters becomes safe text.

        This catches a rename that replaces a different character set.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", 1, 1, "A/B:C*D?")])

            result = run_rename(root)

            self.assertEqual(result.returncode, 0, result.stdout)
            self.assertTrue((root / "01 - A_B_C_D_.flac").exists())

    def test_action_support_sanitize_filename_replaces_each_refused_character(
        self,
    ) -> None:
        """The shared helper replaces every fs rule character with '_'.

        This catches a sanitizer that misses one character from the fs rule.
        """
        self.assertEqual(
            sanitize_filename('a/b<c>d:e"f\\g|h?i*j'),
            "a_b_c_d_e_f_g_h_i_j",
        )

    def test_tty_failure_is_reported_and_leaves_files(self) -> None:
        """An unreadable /dev/tty prompt fails without moving files.

        This catches a prompt error that looks like a declined confirmation.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", 1, 1, "Song")])
            real_open = open

            def fake_open(path, *args, **kwargs):
                if str(path) == "/dev/tty":
                    raise OSError("no controlling tty")
                return real_open(path, *args, **kwargs)

            output = io.StringIO()
            with (
                mock.patch("builtins.open", side_effect=fake_open),
                contextlib.redirect_stdout(output),
            ):
                success = rename_main.process_album(root, False)

            self.assertFalse(success)
            self.assertIn("/dev/tty", output.getvalue())
            self.assertTrue((root / "a.flac").exists())

    def test_partial_rename_failure_restores_earlier_files(self) -> None:
        """A failed move restores every file staged earlier.

        This catches a two-phase rename that leaves temp names behind.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(
                root,
                [("d1/a.flac", 1, 1, "One"), ("d2/b.flac", 2, 1, "Two")],
            )
            blocked = root / "d2"
            os.chmod(blocked, 0o500)
            try:
                result = run_rename(root)
            finally:
                os.chmod(blocked, 0o700)

            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(
                (root / "d1/a.flac").read_text(encoding="utf-8"),
                "data:d1/a.flac",
            )
            self.assertEqual(
                (root / "d2/b.flac").read_text(encoding="utf-8"),
                "data:d2/b.flac",
            )
            self.assertEqual(temp_files(root), [])


if __name__ == "__main__":
    unittest.main()
