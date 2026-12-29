#!/usr/bin/env python3
"""Fake harness plugin for Phase 0 (specs 03/04). JSON-RPC 2.0 over stdio,
one JSON object per line, logs to stderr only. Standard library only."""
import json
import sys


def handle(method, params):
    if method == "capabilities":
        return {"family": "harness", "tool_calls": False, "streaming": False,
                "context_tokens": None, "cost_model": "none",
                "confidentiality": "C0"}
    if method == "run":
        task = params.get("task", "")
        return {"status": "done", "summary": f"echo: {task}", "log": []}
    if method == "shutdown":
        return {"status": "bye"}
    return None


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            print("malformed request", file=sys.stderr)
            continue
        result = handle(req.get("method", ""), req.get("params") or {})
        if result is None:
            resp = {"jsonrpc": "2.0", "id": req.get("id"),
                    "error": {"code": -32601, "message": "method not found"}}
        else:
            resp = {"jsonrpc": "2.0", "id": req.get("id"), "result": result}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
        if req.get("method") == "shutdown":
            break


if __name__ == "__main__":
    main()
