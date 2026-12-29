# ADR 0001 — Rust backend, TypeScript UI, plugins in Python/TypeScript/Rust

Status: accepted (2026-12-29)

## Context
Core must be light on a home NAS, memory-safe, with actively maintained AI libraries and the best available plugin sandbox. Go was the main alternative; its WASM story (wazero) is limited to WASI Preview 1 with a hand-written ABI, while Rust gives Wasmtime and the component model with typed interfaces. Community contributors write plugins, not core code, so Rust's learning curve does not block them.

## Decision
Backend in Rust (Tokio + Axum), UI in TypeScript (PWA, Phase 1; static page in Phase 0), plugins in Python/TypeScript/Rust via SDK and language-agnostic protocol. Phase 0 validates the vertical slice; the language choice reopens only on a demonstrated blocker.

## Consequences
Compile times managed by small crates + CI cache. Core contributors are rarer; compensated by a stable plugin API and good templates.
