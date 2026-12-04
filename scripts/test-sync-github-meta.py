#!/usr/bin/env python3
"""Offline test of sync-github-meta.py with a fake `gh` that keeps two repos in a JSON file."""
import json, os, stat, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FAKE = r'''#!/usr/bin/env python3
import json, os, re, sys
st = json.load(open(os.environ["FAKE_GH_STATE"]))
a = sys.argv[1:]
assert a[0] == "api"
a = [x for x in a[1:] if x != "--paginate"]
method = "GET"
if a[0] == "-X":
    method = a[1]; a = a[2:]
path = a[0].split("?")[0]
fields = {}
labels = []
i = 1
while i < len(a):
    if a[i] in ("-f", "-F"):
        k, v = a[i + 1].split("=", 1)
        if k == "labels[]":
            labels.append(v)
        else:
            fields[k] = v
        i += 2
    else:
        i += 1
m = re.match(r"repos/([^/]+/[^/]+)/(.*)", path)
repo, rest = m.group(1), m.group(2)
r = st[repo]
def save():
    json.dump(st, open(os.environ["FAKE_GH_STATE"], "w"))
if method == "GET":
    if rest == "labels": print(json.dumps(r["labels"]))
    elif rest == "milestones": print(json.dumps(r["milestones"]))
    elif rest == "issues": print(json.dumps(r["issues"]))
    else:
        n = int(rest.split("/")[1]); print(json.dumps(next(x for x in r["issues"] if x["number"] == n)))
elif method == "POST":
    if rest == "labels":
        r["labels"].append({"name": fields["name"], "color": fields["color"], "description": fields.get("description", "")}); save(); print("{}")
    elif rest == "milestones":
        n = len(r["milestones"]) + 1
        r["milestones"].append({"number": n, "title": fields["title"], "state": fields["state"], "description": fields["description"]}); save(); print(json.dumps({"number": n}))
    else:
        n = max([x["number"] for x in r["issues"]] + [0]) + 1
        r["issues"].append({"number": n, "title": fields["title"], "body": fields["body"], "state": "open", "labels": [{"name": l} for l in labels], "milestone": fields.get("milestone")}); save(); print(json.dumps({"number": n}))
elif method == "PATCH":
    n = int(rest.split("/")[1])
    if rest.startswith("milestones/"):
        for x in r["milestones"]:
            if x["number"] == n: x["state"] = fields["state"]; x["description"] = fields["description"]
    else:
        for x in r["issues"]:
            if x["number"] == n: x["state"] = fields["state"]
    save(); print("{}")
'''
SRC, DST = "src/repo", "dst/repo"

def run(env, *args):
    p = subprocess.run([sys.executable, os.path.join(HERE, "sync-github-meta.py"), "--src", SRC, "--dst", DST,
                        "--map", env["MAP"], *args], capture_output=True, text=True, env=env)
    return p.returncode, p.stdout + p.stderr

with tempfile.TemporaryDirectory() as d:
    gh = os.path.join(d, "gh"); open(gh, "w").write(FAKE); os.chmod(gh, os.stat(gh).st_mode | stat.S_IEXEC)
    state = os.path.join(d, "state.json")
    json.dump({
        SRC: {"labels": [{"name": "phase:m0", "color": "aaaaaa", "description": "d"}, {"name": "bug", "color": "bbbbbb"}],
              "milestones": [{"number": 1, "title": "M0", "state": "open", "description": "x"}],
              "issues": [
                  {"number": 1, "title": "one", "body": "B1 refs #2", "state": "open", "labels": [{"name": "phase:m0"}], "milestone": {"title": "M0"}},
                  {"number": 2, "title": "two", "body": "B2", "state": "open", "labels": [], "milestone": None},
                  {"number": 3, "title": "old closed", "body": "", "state": "closed", "labels": [], "milestone": None},
                  {"number": 4, "title": "a PR", "body": "", "state": "open", "labels": [], "milestone": None, "pull_request": {}},
              ]},
        DST: {"labels": [{"name": "bug", "color": "000000"}], "milestones": [],
              "issues": [{"number": 1, "title": "adobe-native /report issue", "body": "", "state": "open", "labels": [], "milestone": None}]},
    }, open(state, "w"))
    env = dict(os.environ, VWL_GH_BIN=gh, FAKE_GH_STATE=state, SRC_GH_TOKEN="s", DST_GH_TOKEN="d", VWL_MIRROR_SLEEP="0", MAP=os.path.join(d, "map.json"))

    rc, out = run(env)                      # dry run changes nothing
    assert rc == 0 and out.startswith("DRY RUN"), out
    assert len(json.load(open(state))[DST]["issues"]) == 1, "dry run wrote"

    rc, out = run(env, "--apply")
    assert rc == 0 and out.startswith("APPLIED"), out
    s = json.load(open(state))[DST]
    assert [l["name"] for l in s["labels"]].count("phase:m0") == 1 and len(s["labels"]) == 2, s["labels"]
    assert [m["title"] for m in s["milestones"]] == ["M0"]
    titles = [i["title"] for i in s["issues"]]
    assert titles == ["adobe-native /report issue", "one", "two"], titles       # closed + PR not mirrored, native untouched
    one = s["issues"][1]
    assert "Mirrored from src/repo#1" in one["body"] and "B1 refs #2" in one["body"]
    assert one["labels"] == [{"name": "phase:m0"}] and one["milestone"] == "1"
    mp = json.load(open(env["MAP"]))
    assert mp == {"1": 2, "2": 3}, mp

    rc, out = run(env, "--apply")           # idempotent
    assert '"issues_created": 0' in out and len(json.load(open(state))[DST]["issues"]) == 3, out

    st = json.load(open(state)); st[SRC]["issues"][0]["state"] = "closed"; json.dump(st, open(state, "w"))
    rc, out = run(env, "--apply")           # source closed -> destination closed, native issue untouched
    s = json.load(open(state))[DST]["issues"]
    assert '"issues_closed": 1' in out and s[1]["state"] == "closed" and s[0]["state"] == "open", out
    st = json.load(open(state)); st[SRC]["milestones"][0]["description"] = "new text"; json.dump(st, open(state, "w"))
    rc, out = run(env, "--apply")           # milestone description drift is propagated, then idempotent
    assert '"milestones_updated": 1' in out and json.load(open(state))[DST]["milestones"][0]["description"] == "new text", out
    rc, out = run(env, "--apply")
    assert '"milestones_updated": 0' in out, out
print("sync-github-meta: all checks passed")
