#!/usr/bin/env python3
"""Makes the release notes from the whole of the commit messages, and checks them.

release-please works out the version and lists the first line of each commit;
it has no setting for the text under it. This puts that text in, by kind (the
"changelog-sections" of release-please-config.json) and by the areas of
.github/notes.json. How a message is written for it: AGENTS.md.

A pull request is squashed into one commit: its title is the commit's first
line, and its description is the rest.

  notes.py write CHANGELOG.md   the newest release in the file, rewritten;
                                printed too, for the pull request
  notes.py check FROM..TO       fails if a commit has no title in the right
                                form, a change in it has no description, or it
                                has an attribution line
  notes.py message FILE         the same for a message not committed yet
  notes.py pull                 the same for a pull request, from PR_TITLE and
                                PR_BODY in the environment

What a pushed commit says cannot be changed. A file
.github/release-notes/<its number, 7 or more digits>.md is used in its place.
"""

import html
import json
import os
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
TYPES = "feat|fix|perf|revert|docs|test|refactor|build|ci|chore|style"
HEADER = re.compile(rf"^({TYPES})(?:\(([^)]*)\))?!?: (.+)$")
# "* **ui:** What changed ([1234567](https://...))", as release-please writes.
ENTRY = re.compile(r"^\* (?:\*\*(.+?):\*\* )?(.+?) (\(\[([0-9a-f]{7,40})\]\(\S+?\)\).*)$")
# GitHub ends the first line of a squashed commit with the pull request's
# number, "(#12)", and release-please makes that a link.
NUMBER = re.compile(r" (?:\(#\d+\)|(\(\[#\d+\]\(\S+?\)\)))$")
RELEASE = re.compile(r"^##+ \[?v?\d")
# Lines that say who or what else made the change.
TOOLS = "claude|codex|copilot|cursor|gemini|chatgpt|openai|aider|devin|windsurf"
ATTRIBUTION = re.compile(
    rf"^\W*(co-authored-by:|claude-session:|(generated|created|made|written) (with|by) \W*({TOOLS})\b)", re.I
)
# release-please's own commits and pull requests.
OWN = re.compile(r"chore(\(\S+\))?: release ")
# A pull request holds 65,536 characters, and there is more than this in it.
ROOM = 60_000


def git(*args):
    done = subprocess.run(["git", *args], capture_output=True, text=True)
    if done.returncode:
        sys.exit(f"git {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout


def split(message):
    """The changes of a commit message: (type, scope, title, lines) of each."""
    found, before = [], ""
    for line in message.strip().splitlines():
        header = HEADER.match(line)
        # Another change begins after an empty line, or right under a header.
        if header and (not found or not before or HEADER.match(before)):
            found.append((header[1], header[2] or "", NUMBER.sub("", header[3].strip()), []))
        elif found:
            found[-1][3].append(line.rstrip())
        before = line.strip()
    return found


def changes(message):
    """The changes of a commit message: (scope, title, description) of each."""
    return [(scope, title, description(lines)) for _, scope, title, lines in split(message)]


def description(lines):
    """What is for the release notes: up to "Internal:", without footers, and
    each paragraph and point on one line, since GitHub breaks lines where the
    text does."""
    out, footer = [], False
    for line in lines:
        text = line.strip()
        if re.match(r"internal:", text, re.I):
            break
        if re.match(r"(BREAKING[ -]CHANGE|Release-As|Co-authored-by|Signed-off-by): ", text, re.I):
            footer = True
            continue
        if not text:
            footer = False
            out.append("")
        elif footer:
            continue
        elif re.match(r"[-*] ", text):
            if out and out[-1] and not out[-1].startswith("- "):
                out.append("")
            out.append("- " + text[2:])
        elif out and out[-1]:
            out[-1] += " " + text
        else:
            out.append(text)
    text = re.sub(r"\n{3,}", "\n\n", "\n".join(out)).strip()
    return "\n".join(safe(line) for line in text.splitlines())


def safe(line):
    """Nothing in it is taken for a heading, a rule, HTML or somebody's name."""
    line = re.sub(r"^(#+ |-{3,}$|={3,}$)", r"\\\1", line)
    parts = re.split(r"(`[^`]*`)", line)
    for i in range(0, len(parts), 2):
        part = parts[i].replace("<", "&lt;").replace(">", "&gt;")
        parts[i] = re.sub(r"(?<!\w)@(?=\w)", "@\u200b", part)
    return "".join(parts)


def message_of(sha):
    for file in sorted((HERE / "release-notes").glob("*.md")):
        if sha.startswith(file.stem) or file.stem.startswith(sha):
            return file.read_text(encoding="utf-8")
    return git("log", "-1", "--format=%B", sha)


def described(scope, title, sha):
    """The scope and description of one line of release-please's."""
    plain = html.unescape(title).strip()
    for other, name, text in changes(message_of(sha)):
        if name == plain:
            return other or scope, text
    print(f"notes.py: {sha} does not say \"{plain}\"", file=sys.stderr)
    return scope, ""


def point(title, link, about):
    """A change as one point of a list, with its own points under it."""
    first, _, more = about.partition("\n\n")
    text = f"- **{title}** {link}"
    if first.startswith("- "):
        more = about
    elif first:
        text += f"<br>{first}"
    more = "\n".join("  " + line if line else "" for line in more.strip().splitlines())
    return text + (f"\n\n{more}" if more else "")


def section(text, short=False):
    """One release as release-please writes it, made into full notes."""
    areas = json.loads((HERE / "notes.json").read_text(encoding="utf-8"))["areas"]
    place = {scope: i for i, area in enumerate(areas) for scope in area["scopes"]}
    names = [area["name"] for area in areas]
    head, *kinds = re.split(r"(?m)^### ", text)
    first, parts, seen = [], [], False
    for kind in kinds:
        name, _, body = kind.partition("\n")
        name, entries, rest = name.strip(), {}, []
        for line in body.strip().splitlines():
            entry = ENTRY.match(line)
            if not entry:
                rest.append(line)
                continue
            seen = True
            scope, title, link, sha = entry.groups()
            number = NUMBER.search(title)
            if number:
                title, link = title[: number.start()], f"{number[1] or number[0].strip()} {link}"
            scope, about = described(scope or "", title, sha)
            if short:
                about = about.split("\n\n")[0]
            entries.setdefault(place.get(scope, place[""]), []).append(point(title, link, about))
        if any(rest):
            # What asks something of the owner has no commit beside it. It stays
            # as it is, before everything else.
            first.append(f"### {name}\n\n" + "\n".join(rest).strip())
        if entries:
            parts.append((name, entries))
    if not seen:
        return text.strip()
    out = [head.strip()] + first
    for name, entries in parts:
        out.append(f"### {name}")
        for at in sorted(entries):
            # With one area there is nothing to sort by.
            out += [f"#### {names[at]}"] if len(names) > 1 else []
            out.append("\n".join(entries[at]))
    return "\n\n".join(out)


def write(name):
    file = Path(name)
    lines = file.read_text(encoding="utf-8").splitlines()
    starts = [i for i, line in enumerate(lines) if RELEASE.match(line)] + [len(lines)]
    if len(starts) < 2:
        sys.exit(f"{name} has no release in it")
    old = "\n".join(lines[starts[0] : starts[1]])
    new = section(old)
    text = "\n".join(lines[: starts[0]] + [new, ""] + lines[starts[1] :])
    file.write_text(text.rstrip() + "\n", encoding="utf-8")
    if len(new) > ROOM:
        print("notes.py: too long for a pull request, so shortened there", file=sys.stderr)
        new = section(old, short=True)
    print(new)


def commits_in(commits):
    """(number, message) of each but the release pull request's own."""
    for sha in git("rev-list", "--no-merges", "--reverse", commits).split():
        message = git("log", "-1", "--format=%B", sha).strip()
        if not OWN.match(message):
            yield sha, message


def fail(bad):
    for line in bad:
        print(f"::error::{line} (AGENTS.md)")
    sys.exit(1 if bad else 0)


def wrong(name, message, better=None):
    """What is wrong with a commit message, or with the better words for it."""
    first = message.partition("\n")[0].strip()
    found = []
    if not HEADER.match(first):
        found.append(f"{name}\"{first}\": the first line is not \"type(scope): What changed\"")
    for _, title, text in changes(better or message):
        if not text:
            found.append(f"{name}\"{title}\" has no description")
    for line in message.splitlines():
        if ATTRIBUTION.match(line):
            found.append(f"{name}\"{line.strip()}\" is an attribution line")
    return found


def check(commits):
    fail([
        line
        for sha, message in commits_in(commits)
        for line in wrong(f"{sha[:7]} ", message, message_of(sha))
    ])


def pull(title, body):
    if not OWN.match(title):
        fail(wrong("", f"{title}\n\n{body}"))


if __name__ == "__main__":
    args = sys.argv[1:]
    if len(args) == 2 and args[0] == "write":
        write(args[1])
    elif len(args) == 2 and args[0] == "check":
        check(args[1])
    elif len(args) == 2 and args[0] == "message":
        fail(wrong("", Path(args[1]).read_text(encoding="utf-8").strip()))
    elif args == ["pull"]:
        pull(os.environ["PR_TITLE"], os.environ.get("PR_BODY", ""))
    else:
        sys.exit(__doc__)
