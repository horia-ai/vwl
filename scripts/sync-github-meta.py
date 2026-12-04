#!/usr/bin/env python3
"""Mirror labels, milestones and OPEN issues from the source repo (horia-ai/vwl) to the Adobe repo.

  python3 scripts/sync-github-meta.py [--apply] [--src horia-ai/vwl] [--dst Adobe-Experience-Platform/vwl]
                                      [--map .vwl/mirror/adobe-issues.json] [--limit N]

Default is a dry run. Idempotent: a source->dest issue map is kept, mapped issues are never created twice, and a
mapped issue whose source was closed is closed on the destination. Issues that exist only on the destination
(for example /report feedback filed by Adobe users) are never touched. Issue numbers inside mirrored bodies still
refer to the SOURCE repo; the footer says so.
Tokens: SRC_GH_TOKEN (default: PAT of the git `origin` URL) and DST_GH_TOKEN (default: GH_TOKEN). Never printed.
"""
import argparse, json, os, re, subprocess, sys, time

GH = os.environ.get("VWL_GH_BIN", "gh")


def gh(token, args, body=None):
    env = dict(os.environ)
    if token:
        env["GH_TOKEN"] = token
    p = subprocess.run([GH] + args, input=body, capture_output=True, text=True, env=env)
    if p.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args[:3])} failed: {p.stderr.strip()[:200]}")
    return p.stdout


def api_list(token, path):
    out = gh(token, ["api", "--paginate", path])
    items = []
    # --paginate concatenates JSON arrays; parse each top-level array
    dec = json.JSONDecoder()
    s = out.strip()
    i = 0
    while i < len(s):
        obj, j = dec.raw_decode(s, i)
        items.extend(obj if isinstance(obj, list) else [obj])
        i = j
        while i < len(s) and s[i].isspace():
            i += 1
    return items


def origin_token():
    try:
        url = subprocess.run(["git", "remote", "get-url", "origin"], capture_output=True, text=True).stdout.strip()
        m = re.match(r"https://[^:]+:([^@]+)@", url)
        return m.group(1) if m else None
    except Exception:
        return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--apply", action="store_true")
    ap.add_argument("--src", default="horia-ai/vwl")
    ap.add_argument("--dst", default="Adobe-Experience-Platform/vwl")
    ap.add_argument("--map", default=".vwl/mirror/adobe-issues.json")
    ap.add_argument("--limit", type=int, default=0)
    a = ap.parse_args()
    src_tok = os.environ.get("SRC_GH_TOKEN") or origin_token()
    dst_tok = os.environ.get("DST_GH_TOKEN") or os.environ.get("GH_TOKEN")
    stats = {"labels": 0, "milestones": 0, "issues_created": 0, "issues_closed": 0, "issues_skipped": 0}

    def write(args, body=None):
        if not a.apply:
            return None
        return json.loads(gh(dst_tok, args, body) or "{}")

    # labels
    have = {l["name"].lower() for l in api_list(dst_tok, f"repos/{a.dst}/labels?per_page=100")}
    for l in api_list(src_tok, f"repos/{a.src}/labels?per_page=100"):
        if l["name"].lower() in have:
            continue
        stats["labels"] += 1
        write(["api", "-X", "POST", f"repos/{a.dst}/labels", "-f", f"name={l['name']}", "-f", f"color={l['color']}",
               "-f", f"description={(l.get('description') or '')[:100]}"])

    # milestones
    dst_all = {m["title"]: m for m in api_list(dst_tok, f"repos/{a.dst}/milestones?state=all&per_page=100")}
    dst_ms = {t: m["number"] for t, m in dst_all.items()}
    stats["milestones_updated"] = 0
    for m in api_list(src_tok, f"repos/{a.src}/milestones?state=all&per_page=100"):
        if m["title"] in dst_ms:
            cur = dst_all[m["title"]]
            if (cur.get("description") or "") != (m.get("description") or "") or cur.get("state") != m["state"]:
                stats["milestones_updated"] += 1
                write(["api", "-X", "PATCH", f"repos/{a.dst}/milestones/{cur['number']}",
                       "-f", f"description={m.get('description') or ''}", "-f", f"state={m['state']}"])
            continue
        stats["milestones"] += 1
        res = write(["api", "-X", "POST", f"repos/{a.dst}/milestones", "-f", f"title={m['title']}",
                    "-f", f"description={m.get('description') or ''}", "-f", f"state={m['state']}"])
        dst_ms[m["title"]] = (res or {}).get("number", 0)

    # issues
    mp = {}
    if os.path.exists(a.map):
        mp = json.load(open(a.map))
    src_issues = [i for i in api_list(src_tok, f"repos/{a.src}/issues?state=all&per_page=100") if "pull_request" not in i]
    src_issues.sort(key=lambda i: i["number"])
    created = 0
    for i in src_issues:
        key = str(i["number"])
        if key in mp:
            if i["state"] == "closed":
                cur = json.loads(gh(dst_tok, ["api", f"repos/{a.dst}/issues/{mp[key]}"]))
                if cur.get("state") == "open":
                    stats["issues_closed"] += 1
                    write(["api", "-X", "PATCH", f"repos/{a.dst}/issues/{mp[key]}", "-f", "state=closed"])
            else:
                stats["issues_skipped"] += 1
            continue
        if i["state"] == "closed":
            continue  # closed history is not mirrored
        if a.limit and created >= a.limit:
            break
        footer = (f"\n\n---\nMirrored from {a.src}#{i['number']} (source of truth for planning). "
                  f"Issue numbers inside the text above refer to {a.src}.")
        args = ["api", "-X", "POST", f"repos/{a.dst}/issues", "-f", f"title={i['title']}", "-f",
                f"body={(i.get('body') or '')[:60000]}{footer}"]
        for l in i.get("labels", []):
            args += ["-f", f"labels[]={l['name']}"]
        ms = (i.get("milestone") or {}).get("title")
        if ms and dst_ms.get(ms):
            args += ["-F", f"milestone={dst_ms[ms]}"]
        res = write(args)
        stats["issues_created"] += 1
        created += 1
        if res:
            mp[key] = res["number"]
            os.makedirs(os.path.dirname(a.map), exist_ok=True)
            json.dump(mp, open(a.map, "w"), indent=2, sort_keys=True)
            time.sleep(float(os.environ.get("VWL_MIRROR_SLEEP", "1")))
    print(("APPLIED " if a.apply else "DRY RUN ") + json.dumps(stats))


if __name__ == "__main__":
    try:
        main()
    except RuntimeError as e:
        print(f"ERROR: {e}", file=sys.stderr)
        sys.exit(1)
