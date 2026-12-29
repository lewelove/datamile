"""Shared Lock field readers and filename rules for Python Action programs."""

from dataclasses import dataclass
import re

MAX_I64 = (1 << 63) - 1
FILENAME_UNSAFE = re.compile(r'[<>:"/\\|?*]')


@dataclass(frozen=True)
class TrackFields:
    """The checked Lock fields one track entry needs for naming."""

    track: dict
    track_number: int
    disc_number: int
    title: object


def sanitize_filename(name):
    """Replace each filename character the fs rule refuses with '_'."""
    return FILENAME_UNSAFE.sub("_", name)


def read_info_number(container, field, default, field_path):
    """Return one Info number, or default when the field is absent."""
    info = container.get("info")
    if info is None:
        return default
    if not isinstance(info, dict):
        raise ValueError(f"{field_path} belongs to an info map that is not an object")
    if field not in info:
        return default

    value = info[field]
    # Python bool is an int subclass, so reject it before the int branch.
    if isinstance(value, bool):
        number = None
    elif isinstance(value, int):
        number = value
    elif isinstance(value, str) and value and all("0" <= ch <= "9" for ch in value):
        number = int(value)
    else:
        number = None

    if number is None or number < 0 or number > MAX_I64:
        raise ValueError(
            f"{field_path} must be a non-negative integer or ASCII digit string "
            "within signed 64 bits"
        )
    return number


def read_scalar_tag(track, field, field_path):
    """Return one scalar text tag, or an empty string when it is absent."""
    tags = track.get("tags")
    if tags is None:
        return ""
    if not isinstance(tags, dict):
        raise ValueError(f"{field_path} belongs to a tags map that is not an object")
    if field not in tags:
        return ""
    value = tags[field]
    if not isinstance(value, str):
        raise ValueError(f"{field_path} must be a string")
    return value
