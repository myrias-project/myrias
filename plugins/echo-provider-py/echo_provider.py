#!/usr/bin/env python3
"""Fake model-provider plugin for Phase 0 (specs 03/04/05). JSON-RPC 2.0 over stdio,
one JSON object per line, logs to stderr only. Standard library only."""
import json
import sys


def handle(method, params):
    if method == "capabilities":
        return {
            "family": "model-provider",
            "tool_calls": False,
            "streaming": False,
            "context_tokens": 4096,
            "cost_model": "none",
            "confidentiality": "C0",
        }
    if method == "complete":
        messages = params.get("messages") or []
        last = messages[-1].get("content", "") if messages else ""
        content = f"echo: {last}"
        input_tokens = sum(len(str(m.get("content", "")).split()) for m in messages)
        output_tokens = len(content.split())
        return {
            "content": content,
            "usage": {"input_tokens": input_tokens, "output_tokens": output_tokens},
        }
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
            resp = {
                "jsonrpc": "2.0",
                "id": req.get("id"),
                "error": {"code": -32601, "message": "method not found"},
            }
        else:
            resp = {"jsonrpc": "2.0", "id": req.get("id"), "result": result}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
        if req.get("method") == "shutdown":
            break


if __name__ == "__main__":
    main()
