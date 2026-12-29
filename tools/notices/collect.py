"""Inventory the selected target and collect license text from local Cargo sources."""
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
SUPPLEMENT = Path(__file__).with_name("registry-supplement.txt")


def command(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True)


def files(crate):
    directory = Path(crate["manifest_path"]).parent
    names = ("licence", "license", "unlicense", "copyright", "copying", "notice")
    paths = set()
    for file in directory.iterdir():
        if not file.name.lower().startswith(names):
            continue
        if file.is_file():
            paths.add(file)
        elif file.is_dir():
            paths.update(child for child in file.rglob("*") if child.is_file())
    if crate.get("license_file"):
        paths.add(directory / crate["license_file"])
    for file in sorted(paths):
        if directory.resolve() not in file.resolve().parents:
            raise ValueError(f"Untrusted license path in {crate['name']}")
        yield file.read_text(encoding="utf-8", errors="replace").strip()


def inventory(voice):
    host = next(line.split()[1] for line in command("rustc", "-vV").splitlines()
                if line.startswith("host: "))
    data = json.loads(command("cargo", "metadata", "--manifest-path", "apps/desktop/Cargo.toml",
                              "--format-version", "1", "--locked", "--offline",
                              "--filter-platform", host, *(["--features", "voice"] if voice else [])))
    entries, documents = [], {}
    without = []
    for item in sorted(data["packages"], key=lambda c: (c["name"], c["version"])):
        if not item["source"]:
            continue
        ident = item["name"] + " " + item["version"]
        author = re.sub(r"\s*<[^>]+>", "", ", ".join(item["authors"]))
        url = item.get("repository") or ("https://crates.io/crates/" + item["name"])
        ids = []
        for doc in files(item):
            if doc:
                number = documents.setdefault(doc, len(documents) + 1)
                ids.append("#" + str(number))
        if not ids:
            without.append(ident)
        refs = ", ".join(ids) if ids else "supplement"
        entries.append(f"{ident} | {item.get('license') or 'see license file'} | {refs}\n  {url}  {author}")
    return host, entries, documents, without


def main():
    if len(sys.argv) not in (2, 3) or sys.argv[2:] not in ([], ["--voice"]):
        raise SystemExit("collect.py OUTPUT [--voice]")
    host, entries, docs, without = inventory(len(sys.argv) == 3)
    with Path(sys.argv[1]).open("w", encoding="utf-8") as output:
        print(f"MicMesh desktop | Cargo inventory for {host}", file=output)
        print("Includes build dependencies. Native archives and model provenance are listed in THIRD_PARTY.md.", file=output)
        print("\n".join(entries), file=output)
        print("\n" + SUPPLEMENT.read_text(encoding="utf-8"), file=output)
        for document, number in docs.items():
            print(f"\n--- License or notice #{number} ---\n\n{document}", file=output)
    print(f"Cargo inventory: {len(entries)} registry packages, {len(docs)} distinct texts, {len(without)} using supplemental notices")


if __name__ == "__main__":
    main()
