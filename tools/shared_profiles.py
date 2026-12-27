#!/usr/bin/env python3
"""Adds the confirmed shared flashing profiles to assets/FlashProfiles.xml.

Run it before a release, with the Cloudflare CLI logged in (`cf auth login`),
and look at the diff before you commit it. It only reads the database.
CF names another `cf` than the one in PATH. `--test` checks the script.
"""

import json
import os
import re
import sqlite3
import subprocess
import sys
from pathlib import Path
from xml.etree import ElementTree
from xml.sax.saxutils import escape

DATABASE = "3ab11a0e-075b-4410-9048-9f5f6b57246f"
LIST = Path(__file__).resolve().parent.parent / "assets" / "FlashProfiles.xml"

# The rule and the order of the service (FlashProfileService/src/index.ts in
# the WPinternals repository): the best profile of a phone comes first.
QUERY = """
SELECT MAX(phone_type) AS type, platform_id, phone_firmware, ffu_firmware, profile,
  COUNT(DISTINCT CASE WHEN outcome = 'success' THEN install_id END) AS installs,
  COUNT(DISTINCT CASE WHEN outcome = 'success' THEN source_hash END) AS networks,
  COUNT(DISTINCT CASE WHEN outcome = 'failed' THEN install_id END) AS failures,
  COALESCE(MAX(CASE WHEN outcome = 'success' THEN chunks_done END), 0) AS chunks
FROM reports
GROUP BY platform_id, phone_firmware, ffu_firmware, profile
HAVING installs >= 2 AND networks >= 2 AND failures < installs
ORDER BY platform_id, phone_firmware, ffu_firmware, installs - failures DESC, chunks DESC
"""

# What the service lets into these columns. They come from strangers.
TEXT = re.compile(r"[A-Za-z0-9._-]{0,64}")
PROFILE = re.compile(r"[A-Za-z0-9+/]{14}==")


def ask_database():
    command = [os.environ.get("CF", "cf"), "d1", "query", DATABASE, "--sql", QUERY]
    answer = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
    if isinstance(answer, dict):
        answer = answer["result"]
    return answer[0]["results"]


def add(xml, rows):
    """The list with the profiles of `rows` for phones it does not have yet."""
    known = {
        tuple(entry.findtext(name, "").lower() for name in ("PlatformID", "PhoneFirmware", "FfuFirmware"))
        for entry in ElementTree.fromstring(xml.encode()).iter("FlashProfile")
    }
    entries = ""
    for row in rows:
        texts = [row[name] for name in ("type", "platform_id", "phone_firmware", "ffu_firmware")]
        if not all(TEXT.fullmatch(text) for text in texts) or not PROFILE.fullmatch(row["profile"]):
            raise ValueError(f"not a profile: {row}")
        key = tuple(text.lower() for text in texts[1:])
        if key in known:
            continue
        known.add(key)
        kind, platform, phone, ffu = map(escape, texts)
        entries += f"""  <!--
    From the shared profiles: worked on {row["installs"]} PCs in {row["networks"]} networks, failed on {row["failures"]}. The longest flash had {row["chunks"]} chunks.
  -->
  <FlashProfile>
    <Type>{kind}</Type>
    <PlatformID>{platform}</PlatformID>
    <PhoneFirmware>{phone}</PhoneFirmware>
    <FfuFirmware>{ffu}</FfuFirmware>
    <Profile>{row["profile"]}</Profile>
  </FlashProfile>
"""
    head, end, tail = xml.rpartition("</FlashProfiles>")
    return head + entries + end + tail, entries.count("<FlashProfile>")


def test():
    database = sqlite3.connect(":memory:")
    database.row_factory = sqlite3.Row
    database.execute(
        "CREATE TABLE reports (install_id, source_hash, phone_type, platform_id COLLATE NOCASE,"
        " phone_firmware COLLATE NOCASE, ffu_firmware COLLATE NOCASE, profile, outcome, chunks_done)"
    )

    def report(platform, profile, install, network, outcome="success", chunks=9):
        row = (install, network, "RM-1", platform, "1.0", "2.0", profile, outcome, chunks)
        database.execute("INSERT INTO reports VALUES (?,?,?,?,?,?,?,?,?)", row)

    a, b = "AQAABAAAAAYAAw==", "AQAABgAAAAgAAw=="
    for install in "123":  # The better one of two, whatever the case of the platform.
        report("Good" if install == "1" else "GOOD", b, install, install)
    for install in "12":
        report("Good", a, install, install, chunks=99)
    for install in "12":
        report("OneNetwork", a, install, "1")
        report("Known", a, install, install)
        report("Fails", a, install, install)
        report("Fails", a, install + "f", install, "failed")
    report("Once", a, "1", "1")
    report("Once", a, "1", "2")

    rows = [dict(row) for row in database.execute(QUERY)]
    old = (
        "<FlashProfiles>\n  <FlashProfile><PlatformID>KNOWN</PlatformID><PhoneFirmware>1.0</PhoneFirmware>"
        "<FfuFirmware>2.0</FfuFirmware></FlashProfile>\n</FlashProfiles>\n"
    )
    new, count = add(old, rows)
    added = ElementTree.fromstring(new).findall("FlashProfile")[1:]
    assert count == len(added) == 1, new
    assert added[0].findtext("PlatformID").lower() == "good"
    assert added[0].findtext("Profile") == b
    assert add(new, rows) == (new, 0)
    try:
        add(old, [{**rows[0], "type": "--><x>"}])
    except ValueError:
        return
    raise AssertionError("a bad text got in")


if __name__ == "__main__":
    if sys.argv[1:] == ["--test"]:
        test()
        print("ok")
    else:
        found = ask_database()
        # Bytes, so that the line ends stay as they are.
        text, number = add(LIST.read_bytes().decode(), found)
        LIST.write_bytes(text.encode())
        print(f"{len(found)} confirmed profiles, {number} added to {LIST}")
