#!/usr/bin/env python3
"""Render README.md for a distribution (reads the public README on stdin, writes the result to stdout).

  python3 scripts/render-readme.py internal < README.md > .github/README.md

The root README.md is the public (external) one. Regions wrapped in `<!-- dist:NAME --> ... <!-- /dist:NAME -->`
are replaced by scripts/readme-dist.json -> <dist>.blocks.NAME for another distribution; then the word replacements
run and lines that only make sense for the public repo are dropped, so each repo shows only its own wording.
`external` returns the input unchanged. scripts/sync-remotes.sh uses this to give the Adobe repo its own README.
"""
import json, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))


def render(text, dist, cfg):
    if dist == "external":
        return text
    d = cfg[dist]

    def block(m):
        name = m.group(1)
        if name not in d["blocks"]:
            raise SystemExit(f"render-readme: no '{name}' block for {dist}")
        return d["blocks"][name]

    text = re.sub(r"<!-- dist:([\w-]+) -->.*?<!-- /dist:\1 -->", block, text, flags=re.S)
    for old, new in d["replace"]:
        text = text.replace(old, new)
    drop = d.get("dropLinesContaining", [])
    return "".join(l for l in text.splitlines(keepends=True) if not any(x in l for x in drop))


def main(argv):
    if len(argv) != 2 or argv[1] not in ("internal", "external"):
        raise SystemExit("usage: render-readme.py internal|external < README.md")
    cfg = json.load(open(os.path.join(HERE, "readme-dist.json")))
    sys.stdout.write(render(sys.stdin.read(), argv[1], cfg))


if __name__ == "__main__":
    main(sys.argv)
