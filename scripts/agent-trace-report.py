#!/usr/bin/env python3
"""Agent trace report from the OpenCode session DB (M0-COST-004).

  python3 scripts/agent-trace-report.py [--db PATH] [--session ID | --task TEXT | --since EPOCH] [--json] [--limit N]

Reads session_v2 / session_message / session_part (copies the DB first: it is WAL-mode and live).
Secret-safe: prints paths, counts and sizes only, never message text. Missing data is reported as UNKNOWN.
"""
import argparse, collections, json, os, shutil, sqlite3, sys, tempfile

DEFAULT_DB = os.path.expanduser("~/.local/share/opencode/opencode.db")


def open_copy(path):
    tmp = tempfile.mkdtemp(prefix="vwl-trace-")
    dst = os.path.join(tmp, "oc.db")
    shutil.copy(path, dst)
    for ext in ("-wal", "-shm"):
        if os.path.exists(path + ext):
            shutil.copy(path + ext, dst + ext)
    return sqlite3.connect(dst), tmp


def sessions(con, session=None, task=None, since=None, limit=20):
    q = "select id,title,time_created from session_v2"
    cond, args = [], []
    if session:
        cond.append("id=?"); args.append(session)
    if task:
        cond.append("title like ?"); args.append(f"%{task}%")
    if since:
        cond.append("time_created>=?"); args.append(int(since) * 1000)
    if cond:
        q += " where " + " and ".join(cond)
    q += " order by time_created desc limit ?"
    args.append(limit)
    return con.execute(q, args).fetchall()


def analyze(con, sid, title, created):
    rows = con.execute(
        "select data from session_message where session_id=? and type='assistant' order by seq", (sid,)
    ).fetchall()
    if not rows:
        return {"session": sid, "title": title, "steps": 0, "note": "UNKNOWN (no assistant messages)"}
    tot = collections.Counter()
    per_model = collections.defaultdict(collections.Counter)
    tools = collections.defaultdict(lambda: [0, 0])
    reads = collections.Counter()
    big = []
    input_growth = []
    t_first = t_last = None
    model_s = 0.0
    for (raw,) in rows:
        d = json.loads(raw)
        t = d.get("time", {})
        if t.get("created"):
            t_first = min(t_first or t["created"], t["created"])
        if t.get("completed"):
            t_last = max(t_last or t["completed"], t["completed"])
            model_s += (t["completed"] - t.get("created", t["completed"])) / 1000
        tk = d.get("tokens", {})
        cache = tk.get("cache", {})
        for k, v in (("input", tk.get("input", 0)), ("output", tk.get("output", 0)),
                     ("reasoning", tk.get("reasoning", 0)), ("cache_read", cache.get("read", 0)),
                     ("cost", d.get("cost", 0) or 0)):
            tot[k] += v
        m = d.get("model", {})
        key = f"{m.get('providerID', 'UNKNOWN')}/{m.get('id', 'UNKNOWN')}"
        per_model[key]["steps"] += 1
        per_model[key]["cost"] += d.get("cost", 0) or 0
        input_growth.append(tk.get("input", 0))
        for part in d.get("content", []):
            if part.get("type") != "tool":
                continue
            name = part.get("name", "UNKNOWN")
            st = part.get("state", {}) or {}
            res = "".join(x.get("text", "") for x in st.get("content", []) if isinstance(x, dict))
            tools[name][0] += 1
            tools[name][1] += len(res)
            inp = st.get("input", {}) or {}
            ident = inp.get("path") or inp.get("pattern") or str(inp.get("command", ""))[:80]
            big.append((len(res), f"{name} {ident}"))
            if name == "read" and inp.get("path"):
                reads[inp["path"]] += 1
    pick = lambda i: input_growth[i] if len(input_growth) > i else None
    return {
        "session": sid,
        "title": title,
        "steps": len(rows),
        "wall_s": round(((t_last or 0) - (t_first or 0)) / 1000),
        "model_generation_s": round(model_s),
        "tokens": {"input": tot["input"], "output": tot["output"], "reasoning": tot["reasoning"],
                   "cache_read": tot["cache_read"]},
        "cost": round(tot["cost"], 4),
        "input_growth": {"step1": pick(0), "step5": pick(4), "step10": pick(9), "last": input_growth[-1]},
        "tools": {k: {"calls": v[0], "result_chars": v[1]} for k, v in sorted(tools.items(), key=lambda x: -x[1][1])},
        "repeated_reads": [{"path": p, "reads": n} for p, n in reads.most_common(5) if n > 1],
        "biggest_results": [{"chars": n, "what": w} for n, w in sorted(big, reverse=True)[:5]],
        "models": {k: {"steps": int(v["steps"]), "cost": round(v["cost"], 4)} for k, v in per_model.items()},
    }


def render(r):
    if not r.get("steps"):
        return f"{r['session']} {r.get('title','')}: {r.get('note')}"
    t = r["tokens"]
    out = [
        f"== {r['session']}  {r['title']}",
        f"  steps {r['steps']}  wall {r['wall_s']}s  model {r['model_generation_s']}s  cost ${r['cost']:.2f}",
        f"  tokens: fresh input {t['input']:,}  output {t['output']:,}  reasoning {t['reasoning']:,}  cache read {t['cache_read']:,}",
        f"  input growth: step1 {r['input_growth']['step1']}  step5 {r['input_growth']['step5']}  "
        f"step10 {r['input_growth']['step10']}  last {r['input_growth']['last']}",
        "  tools: " + ", ".join(f"{k} x{v['calls']} ({v['result_chars']:,} chars)" for k, v in r["tools"].items()),
    ]
    if r["repeated_reads"]:
        out.append("  repeated reads: " + ", ".join(f"{x['path']} x{x['reads']}" for x in r["repeated_reads"]))
    out.append("  biggest results: " + "; ".join(f"{x['chars']:,} {x['what']}" for x in r["biggest_results"][:3]))
    out.append("  models: " + ", ".join(f"{k} ({v['steps']} steps, ${v['cost']:.2f})" for k, v in r["models"].items()))
    return "\n".join(out)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", default=DEFAULT_DB)
    ap.add_argument("--session")
    ap.add_argument("--task")
    ap.add_argument("--since", type=int)
    ap.add_argument("--limit", type=int, default=5)
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args(argv)
    if not os.path.exists(a.db):
        print(f"UNKNOWN: no OpenCode database at {a.db}", file=sys.stderr)
        return 2
    con, tmp = open_copy(a.db)
    try:
        reports = [analyze(con, s, t, c) for s, t, c in sessions(con, a.session, a.task, a.since, a.limit)]
    finally:
        con.close()
        shutil.rmtree(tmp, ignore_errors=True)
    if a.json:
        print(json.dumps(reports, indent=2))
    else:
        print("\n".join(render(r) for r in reports) or "no matching sessions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
