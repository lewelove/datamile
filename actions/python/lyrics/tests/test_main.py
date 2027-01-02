"""Behaviour tests for the lyrics Action."""

import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import main as lyrics_main

MISSING = object()


class FakeSong:
    lyrics = "[Verse]\nHello\n"


class FakeGenius:
    def __init__(self, _token):
        self.verbose = False
        self.remove_section_headers = False

    def search_song(self, _title, _artist):
        return FakeSong()


def write_album(root: Path, tracks, album_info=MISSING, album_artist="Artist") -> None:
    lock = {
        "album": {
            "id": "album-1",
            "tags": {"albumartist": album_artist, "album": "Album"},
            "nodes": {"track": []},
        }
    }
    if album_info is not MISSING:
        lock["album"]["info"] = album_info
    for rel_path, track_number, disc_number, title in tracks:
        path = root / rel_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("audio", encoding="utf-8")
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


def run_lyrics(root: Path) -> tuple[bool, str]:
    output = io.StringIO()
    with (
        mock.patch.object(lyrics_main.lyricsgenius, "Genius", FakeGenius),
        contextlib.redirect_stdout(output),
    ):
        success = lyrics_main.get_album_lyrics(root, "token", None)
    return success, output.getvalue()


class LyricsActionTests(unittest.TestCase):
    def test_absent_info_uses_default_numbers(self) -> None:
        """Missing info fields use track 0 and disc 1.

        This catches a missing default that drops the track or uses the
        wrong number.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", MISSING, MISSING, "Song")], album_info={})

            success, output = run_lyrics(root)

            self.assertTrue(success, output)
            self.assertTrue((root / "Lyrics" / "00 - Song.txt").exists())

    def test_digit_strings_and_integers_are_accepted(self) -> None:
        """Integer and ASCII digit string values follow the Info.number rule.

        This catches digit strings and multi-disc prefixes that do not
        format as numbers.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(
                root,
                [
                    ("a.flac", 7, "2", "Song"),
                    ("b.flac", "08", 1, "Other"),
                ],
                album_info={"total_discs": "2"},
            )

            success, output = run_lyrics(root)

            self.assertTrue(success, output)
            self.assertTrue((root / "Lyrics" / "2.07 - Song.txt").exists())
            self.assertTrue((root / "Lyrics" / "1.08 - Other.txt").exists())

    def test_title_special_characters_use_the_shared_filename_rule(self) -> None:
        """A title with characters the fs rule refuses becomes safe text.

        This catches a lyrics filename that replaces a different character set.
        """
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            write_album(root, [("a.flac", 1, 1, "A/B:C*D?")])

            success, output = run_lyrics(root)

            self.assertTrue(success, output)
            self.assertTrue((root / "Lyrics" / "01 - A_B_C_D_.txt").exists())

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

                success, output = run_lyrics(root)

                self.assertFalse(success, f"total_discs={value!r}")
                self.assertIn("album.info.total_discs", output)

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
                    write_album(
                        root,
                        [("a.flac", track_number, disc_number, "Song")],
                        album_info={"total_discs": 1},
                    )

                    success, output = run_lyrics(root)

                    field_path = f"track.info.{field}"
                    self.assertFalse(success, f"{field}={value!r}")
                    self.assertIn(field_path, output)

if __name__ == "__main__":
    unittest.main()
