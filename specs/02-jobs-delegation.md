# Spec 02 — Job queue and temporary-agent delegation

## Purpose
Persistent job queue with restart recovery, and bounded delegation to
temporary agents. Step 0.3. Proves Phase 0 exit criterion 1.

## Requirements covered
EX-ARCH-3 (persistent queue, visible state, failure reason, restart
recovery), EX-AGENT-2 (temporary agent charter, ephemeral memory),
EX-AGENT-4 (confidentiality propagation, permissions subset),
EX-AGENT-5 (bounded delegation), EX-AGENT-6 (typed messages).

## Behaviour

### Jobs
- Table `jobs(id, kind, payload_json, state, failure_reason, agent_id,
  parent_job_id, budget_json, deadline_at, result_json, created_at,
  started_at, finished_at)`;
  `state ∈ {pending, running, done, failed, cancelled}`.
- Enqueue returns the job id immediately; execution is asynchronous
  (Tokio). State and failure reason are queryable at all times.
- **Restart recovery**: at startup, jobs found `running` are handled by
  kind: idempotent kinds return to `pending`; non-idempotent kinds become
  `failed` with reason `interrupted_by_restart`. Never silently lost,
  never silently duplicated.
- A job that exceeds its deadline is cancelled; reason `deadline_exceeded`.
  Deadlines are validated as RFC 3339 on enqueue and checked **before**
  execution, **during** execution (inside delegation steps), and
  immediately **before** committing completion.
- Cancelling a job (`cancel_job`) only transitions jobs in `pending` or
  `running` state; attempting to cancel a finished (`done`, `failed`, or
  `cancelled`) job is refused without overwriting its state. Completing a
  running job checks `WHERE state = 'running'` so a concurrent cancellation
  during execution is never overwritten.
- Budgets (`budget_json`): malformed JSON or invalid/negative numeric
  fields are **refused** (never treated as "not exceeded"). Call usage
  (`used_calls`) is actually debited when a job runs and propagated up the
  `parent_job_id` chain; a delegated child job inherits its parent's
  remaining `max_calls` and cannot exceed it (`EX-AGENT-5`). Real monetary
  cost metering (`used_cost_cents`) awaits Phase 1 model providers.
- Handler panic/error → `failed` with the step reached and error message;
  the queue keeps processing other jobs.
- Phase 0 job kinds: `echo` (returns payload, proves the pipe) and
  `delegate` (below). Real kinds arrive with later phases.

### Delegation to a temporary agent
- `delegate(parent_agent, charter)` creates a temporary agent with a bounded
  charter: objective, provided context, allowed tools, budget
  (cost/time/calls), max confidentiality, deadline.
- The temporary agent's memory is ephemeral: working items are written
  under its own agent id and, at the end, are **erased by default**
  (`memory_fate = "erase"` when omitted), or **archived** to the creator's
  `journal` layer (`memory_fate = "archive"`, keeping origin
  `archived_from:<temp_id>`, audit-logged as `delegation.archived`), or
  **promoted** to the creator (`memory_fate = "promote_to_creator"`,
  audit-logged as `memory.promoted`). Any unknown `memory_fate` value is
  refused with an explicit error — never silently treated as `erase`.
- Confidentiality comes from the delegation charter (`confidentiality`,
  default `"C1"`, and `max_confidentiality`, default `confidentiality`),
  never hard-coded. Both are validated against `{C0, C1, C2, C3}`; working
  memory uses `confidentiality` and the response message is routed through
  `send_agent_message`, enforcing `max_confidentiality`.
- Result is structured (`result_json`: status, summary, artefacts) and
  returned to the creator via a typed `agent_messages` row
  (`kind ∈ {request, response, delegation, notification}`, carrying the
  confidentiality level of its content).
- Bounds: max delegation depth (default 3), max concurrent temporary
  agents (default 8), budgets inherited and debited from the creator,
  cascade cancellation (cancelling a parent cancels descendants),
  loop detection (same objective+creator chain repeated → refused).
- A temporary agent's permissions are a subset of its creator's; its max
  confidentiality never exceeds the charter's. Delegation never bypasses
  approvals or confidentiality policy.
- A temporary agent can be promoted to permanent by the user (identity and
  memory kept, kind changes, audit-logged).

## Edge cases and errors
- Delegation beyond max depth / concurrency: refused with typed reason,
  no agent or job created.
- Creator disabled mid-delegation: running children finish or are cancelled
  per charter flag; result still journalised.
- Budget exhausted mid-job: job fails `budget_exceeded`, partial result kept.
- Message content above the recipient's max confidentiality: refused and
  audit-logged, content not stored in the message row.

## Acceptance criteria
1. Fake task: enqueue → delegate → temporary agent runs → structured result
   journalised → core restart → job and result still queryable (exit
   criterion 1).
2. A `running` job at restart is recovered per its kind, with reason.
3. Ephemeral memory is gone after completion unless promotion was explicit.
4. Depth, concurrency, budget, deadline and confidentiality bounds all
   refuse cleanly with typed reasons.
5. Cascade cancellation reaches all descendants.

## Tests to write
- `fake_task_traverses_queue_and_survives_restart`
- `running_job_recovers_on_restart_by_kind`
- `failed_job_records_step_and_reason`
- `temporary_agent_memory_erased_by_default`
- `promotion_to_creator_memory_is_explicit_and_audited`
- `delegation_depth_limit_refused`
- `cascade_cancellation_reaches_descendants`
- `message_above_max_confidentiality_refused`
- `invalid_budget_json_is_refused`
- `delegation_budget_is_debited_and_inherited_from_parent`
- `deadline_checked_during_execution`
- `delegation_memory_fate_archive_saves_to_journal_and_unknown_refused`
- `delegation_uses_charter_confidentiality_and_enforces_max`

## Out of scope
Scheduling/cron (Phase 3 spaces), priorities beyond FIFO, distributed
workers, real model/harness execution inside jobs (Phases 1–2).
