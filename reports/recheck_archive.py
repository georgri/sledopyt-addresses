"""Replay the frozen cases in the HTML report against the verify_archive Rust example."""
import argparse
from collections import Counter
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import subprocess


class Cases(HTMLParser):
    def __init__(self):
        super().__init__()
        self.reading = False
        self.payload = []

    def handle_starttag(self, tag, attrs):
        self.reading = tag == "script" and dict(attrs).get("id") == "cases"

    def handle_data(self, data):
        if self.reading:
            self.payload.append(data)

    def handle_endtag(self, tag):
        if tag == "script":
            self.reading = False


def number(label):
    label = label.casefold().replace("лит", "")
    return re.sub(r"^(?:влд|двлд|зд|соор)(?=[0-9])", "", label)


def match(expected, returned):
    target = number(expected)
    values = {number(label) for label in returned}
    if target in values:
        return "full"
    for value in values:
        plain, fractional = sorted((value, target), key=len)
        if plain.isdecimal() and re.fullmatch(re.escape(plain) + r"/[0-9]+", fractional):
            return "numerator"
    return "miss"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("probe", help="path to the compiled verify_archive example")
    parser.add_argument("kladr", help="BASE.7z or an extracted directory")
    parser.add_argument("gar", help="GAR overlay JSON")
    parser.add_argument("--report", type=Path, default=Path(__file__).with_name(
        "sledopyt-archive-2026-12-05-recheck.html"))
    args = parser.parse_args()
    html = Cases()
    html.feed(args.report.read_text(encoding="utf-8"))
    cases = json.loads("".join(html.payload))
    requests = {}
    groups = []
    for case in cases:
        queries = {}
        for mode in ("original", "clue", "assisted"):
            keys = [(city, expr, case["street"]) for city in case["cities"] for expr in case[mode]]
            queries[mode] = keys
            for key in keys:
                requests.setdefault(key, dict(zip(("city", "formula", "street"), key)))
        groups.append(queries)
    result = subprocess.run([args.probe, args.kladr, args.gar], text=True, check=True,
                            input="".join(json.dumps(q, ensure_ascii=False) + "\n" for q in requests.values()),
                            stdout=subprocess.PIPE)
    rows = dict(zip(requests, map(json.loads, result.stdout.splitlines()), strict=True))
    stats = {mode: Counter() for mode in ("original", "clue", "assisted_additional")}
    for case, queries in zip(cases, groups):
        verdict = {}
        for mode, keys in queries.items():
            houses = {h for k in keys for h in rows[k].get("houses", [])}
            verdict[mode] = match(case["house"], houses)
        for mode in ("original", "clue"):
            stats[mode][verdict[mode]] += 1
        if verdict["clue"] == "miss" and queries["assisted"]:
            stats["assisted_additional"][verdict["assisted"]] += 1
    print(json.dumps({"cases": len(cases), **stats}, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
