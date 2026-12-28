#!/usr/bin/env python3
import os
import sys
import json
import re
import argparse
from pathlib import Path
import lyricsgenius

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from lock_fields import TrackFields, read_info_number

def clean_genius_lyrics(lyrics, title):
    if not lyrics:
        return ""

    lines = lyrics.split("\n")
    if lines and "Contributors" in lines[0]:
        lines.pop(0)

    filtered_lines = []
    for line in lines:
        trimmed = line.strip()
        if trimmed.startswith("[") and trimmed.endswith("]"):
            filtered_lines.append("")
            continue
        filtered_lines.append(trimmed)

    cleaned = "\n".join(filtered_lines)

    cleaned = re.sub(r"\(\s*\n\s*", "(", cleaned)
    cleaned = re.sub(r"\s*\n\s*\)", ")", cleaned)
    cleaned = re.sub(r"\n{3,}", "\n\n", cleaned)

    cleaned = re.sub(r"[0-9]*Embed$", "", cleaned)
    cleaned = cleaned.strip()

    return cleaned

def sanitize_filename(name):
    return re.sub(r'[<>:"/\\|?*]', '_', name)


def get_album_lyrics(target_dir, access_token, mpd_file):
    lock_file = target_dir / "album.lock.json"
    if not lock_file.exists():
        print(f"\033[31mError: album.lock.json not found in {target_dir}\033[0m")
        return False

    with open(lock_file, "r", encoding="utf-8") as f:
        album_lock = json.load(f)

    album_meta = album_lock.get("album", {})
    album_tags = album_meta.get("tags", {})
    album_artist = album_tags.get("albumartist")
    tracks = album_meta.get("nodes", {}).get("track", [])

    if not album_artist or not tracks:
        print("\033[31mError: Invalid metadata structure in lock data.\033[0m")
        return False

    try:
        total_discs = read_info_number(
            album_meta, "total_discs", 1, "album.info.total_discs"
        )
        track_entries = []
        for track in tracks:
            track_num = read_info_number(
                track, "tracknumber", 0, "track.info.tracknumber"
            )
            disc_num = read_info_number(
                track, "discnumber", 1, "track.info.discnumber"
            )
            tags = track.get("tags", {})
            title = tags.get("title")
            track_entries.append(TrackFields(track, track_num, disc_num, title))
    except ValueError as error:
        print(f"\033[31mError: {error}\033[0m")
        return False

    genius = lyricsgenius.Genius(access_token)
    genius.verbose = False
    genius.remove_section_headers = False

    lyrics_dir = target_dir / "Lyrics"
    lyrics_dir.mkdir(exist_ok=True)

    print(f"\033[1;36mFetching lyrics for: {album_artist} - {album_tags.get('album')}\033[0m")

    playing_idx = None
    if mpd_file:
        mpd_normalized = mpd_file.lstrip("/")
        for i, entry in enumerate(track_entries):
            t_path = entry.track.get("location", {}).get("path", "")
            if t_path:
                track_abs = str((target_dir / t_path).resolve())
                if track_abs.endswith(f"/{mpd_normalized}") or track_abs == mpd_file:
                    playing_idx = i
                    break

    def fetch_for_track(entry):
        title = entry.title

        if not title:
            return

        track_num = str(entry.track_number).zfill(2)
        disc_num = str(entry.disc_number)
        safe_title = sanitize_filename(title)

        if total_discs > 1:
            filename = f"{disc_num}.{track_num} - {safe_title}.txt"
        else:
            filename = f"{track_num} - {safe_title}.txt"

        dest_path = lyrics_dir / filename

        if dest_path.exists():
            print(f"  \033[90mSkipping: {title} (File exists)\033[0m")
            return

        try:
            song = genius.search_song(title, album_artist)
            if song:
                cleaned_text = clean_genius_lyrics(song.lyrics, title)
                with open(dest_path, "w", encoding="utf-8") as lf:
                    lf.write(cleaned_text)
                print(f"  \033[32m✔ Saved: {title}\033[0m")
            else:
                print(f"  \033[33mNot found: {title}\033[0m")
        except Exception as e:
            print(f"  \033[31mError fetching {title}: {e}\033[0m")

    if playing_idx is not None:
        fetch_for_track(track_entries[playing_idx])

    for i, entry in enumerate(track_entries):
        if i == playing_idx:
            continue
        fetch_for_track(entry)

    return True

def main():
    parser = argparse.ArgumentParser(description="Fetch album track lyrics from Genius.")
    parser.add_argument("--path", required=True, type=Path, help="Target album directory")
    parser.add_argument("--token", type=str, help="Genius access token")
    parser.add_argument("--playing-file", type=str, help="Currently playing track relative path")

    args = parser.parse_args()
    target_dir = args.path.resolve()

    if not target_dir.is_dir():
        print(f"\033[31mError: Path '{target_dir}' is not a directory.\033[0m")
        sys.exit(1)

    token = args.token or os.environ.get("GENIUS_ACCESS_TOKEN") or os.environ.get("GENIUS_API_KEY")
    if not token:
        print("\033[31mError: Genius Access Token is required via --token or GENIUS_ACCESS_TOKEN env var.\033[0m")
        sys.exit(1)

    success = get_album_lyrics(target_dir, token, args.playing_file)
    if not success:
        sys.exit(1)

if __name__ == "__main__":
    main()
