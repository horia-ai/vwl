#!/usr/bin/env python3
"""Offline test of agent-trace-report.py with a fixture OpenCode DB."""
import importlib.util, json, os, sqlite3, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "agent-trace-report.py")


def msg(created, completed, tin, tout, tools, cost=0.5, model="azure/gpt-5.4", provider="copilot_api"):
    return json.dumps({
        "time": {"created": created, "completed": completed},
        "model": {"id": model, "providerID": provider},
        "cost": cost,
        "tokens": {"input": tin, "output": tout, "reasoning": 10, "cache": {"read": 100, "write": 0}},
        "content": [{"type": "text", "text": "SECRET TEXT MUST NOT APPEAR"}] + tools,
    })


def tool(name, inp, res):
    return {"type": "tool", "name": name, "state": {"status": "completed", "input": inp,
                                                     "content": [{"type": "text", "text": res}]}}


with tempfile.TemporaryDirectory() as d:
    db = os.path.join(d, "oc.db")
    con = sqlite3.connect(db)
    con.execute("create table session_v2 (id text primary key, title text, time_created integer)")
    con.execute("create table session_message (id text primary key, session_id text, type text, seq integer, "
                "time_created integer, time_updated integer, data text)")
    con.execute("create table session_part (message_id text, session_id text, ordinal integer, type text, call_id text, "
                "time_created integer, time_updated integer)")
    con.execute("insert into session_v2 values ('ses_A','Worktree list JSON output',1000000)")
    con.execute("insert into session_v2 values ('ses_B','Other',2000000)")
    rows = [
        msg(1000, 5000, 1000, 50, [tool("read", {"path": "a.rs"}, "x" * 600)]),
        msg(6000, 9000, 3000, 70, [tool("read", {"path": "a.rs"}, "y" * 400), tool("grep", {"pattern": "foo"}, "z" * 20)]),
        msg(10000, 20000, 9000, 90, [tool("shell", {"command": "cargo test -p x"}, "w" * 100)], cost=1.0),
    ]
    for i, r in enumerate(rows):
        con.execute("insert into session_message values (?,?,?,?,?,?,?)", (f"m{i}", "ses_A", "assistant", i, 0, 0, r))
    con.execute("insert into session_message values ('mu','ses_A','user',9,0,0,?)", (json.dumps({"text": "SECRET USER"}),))
    con.commit(); con.close()

    p = subprocess.run([sys.executable, SCRIPT, "--db", db, "--session", "ses_A", "--json"], capture_output=True, text=True)
    assert p.returncode == 0, p.stderr
    assert "SECRET" not in p.stdout, "message text must never be printed"
    r = json.loads(p.stdout)[0]
    assert r["steps"] == 3 and r["wall_s"] == 19, r
    assert r["tokens"]["input"] == 13000 and r["tokens"]["output"] == 210 and r["tokens"]["cache_read"] == 300, r
    assert abs(r["cost"] - 2.0) < 1e-9, r
    assert r["input_growth"] == {"step1": 1000, "step5": None, "step10": None, "last": 9000}, r
    assert r["tools"]["read"] == {"calls": 2, "result_chars": 1000}, r
    assert r["tools"]["shell"]["calls"] == 1 and r["tools"]["grep"]["result_chars"] == 20, r
    assert r["repeated_reads"] == [{"path": "a.rs", "reads": 2}], r
    assert r["biggest_results"][0] == {"chars": 600, "what": "read a.rs"}, r
    assert r["models"]["copilot_api/azure/gpt-5.4"]["steps"] == 3, r

    p = subprocess.run([sys.executable, SCRIPT, "--db", db, "--task", "Worktree"], capture_output=True, text=True)
    assert "ses_A" in p.stdout and "ses_B" not in p.stdout and "SECRET" not in p.stdout, p.stdout
    assert "repeated reads: a.rs x2" in p.stdout, p.stdout

    p = subprocess.run([sys.executable, SCRIPT, "--db", db, "--session", "ses_B"], capture_output=True, text=True)
    assert "UNKNOWN" in p.stdout, p.stdout
    p = subprocess.run([sys.executable, SCRIPT, "--db", os.path.join(d, "missing.db")], capture_output=True, text=True)
    assert p.returncode == 2 and "UNKNOWN" in p.stderr, (p.returncode, p.stderr)
print("agent-trace-report: all checks passed")
