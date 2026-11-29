# SwarmAI for Rust

The Rust framework supports sequential and dependency-layered parallel workflows.
Define tasks with IDs, descriptions, agents, and optional dependencies, then
call `swarm_ai::run_sequential`. An agent can be a Rust closure or a type
implementing `Agent`.

The runner validates the dependency graph before executing tasks. Tasks without
dependencies receive all earlier outputs. Tasks with dependencies receive the
declared outputs in execution order. A failed task contributes its error to
the context and marks the overall run unsuccessful. The last task supplies the
final result. String inputs replace `{key}` placeholders for each run.

Run the two-agent example and integration tests from this directory.

```sh
cargo run --example sequential
cargo test
```

The example uses local agents and requires no credentials. For parallel work,
use `ParallelTask` and `run_parallel` with a nonzero concurrency limit. Each
layer finishes before its dependents begin.

The `llm` module provides provider-neutral chat requests and responses, model
agents, and typed tool definitions. The native Ollama client supports blocking
chat and incremental streaming through `/api/chat`. The sibling
[examples project](../swarm-ai-rust-examples/README.md) exercises both paths.

Migration is in progress. Remaining areas include additional process strategies,
durable memory backends, lifecycle events, additional model providers,
the workflow DSL, tool integrations, and the enterprise and distributed modules.

For reviewer-led refinement, use `iterative::IterativeProcess`. Workers receive
the previous review as context on each new pass. The result retains the worker
outputs and verdict for each iteration, exposes the final draft, and reports
approval separately from execution success. Use `run_with_events` to observe
task execution and reviewer decisions.

Use `graph::SwarmGraph` for stateful branching and cycles. Each node reads an
immutable `AgentState` and returns a partial update. The state schema applies
per-key merge rules, including counters, list accumulation, text concatenation
and custom reducers. Compile the graph before running it and supply a step limit
to bound cycles. A successful run includes the final state and visited nodes.

Use `run_checkpointed` with a workflow ID and a `CheckpointSaver` to record
the initial state and each completed node and routing decision. `resume`
continues from the saved destination with the original step count. The built-in
store keeps history in memory. Checkpoints support Serde serialization for
applications that persist them elsewhere. If a node performs an external
side effect and checkpoint persistence then fails, a retry can repeat that
effect.

Generate Mermaid flowcharts with `diagram::tasks_mermaid` for task dependencies
or `CompiledGraph::mermaid` for functional workflows. Declare labeled
destinations with `add_branches` to validate and display conditional routes.

Load a task workflow with `dsl::Workflow::load` or parse a YAML string with
`Workflow::parse`. The loader supports sequential, parallel and iterative
processes, named agents and tools, model selection, temperature, expected
outputs and task dependencies. Double-brace variables expand inside YAML
string values and keys at load time. Quote a scalar consisting entirely of a
placeholder. Single-brace task inputs expand at execution. Unsupported DSL
fields produce a load error. The examples project includes a runnable YAML
research brief.

A YAML `budget` applies to all model calls in one workflow run. Configure
`maxTokens`, `maxCostUsd`, `onExceeded` (`WARN` or `HARD_STOP`) and
`warningThresholdPercent`. For Rust-defined workflows wrap the model client in
`BudgetedClient` and share its tracker across the agents. Usage becomes known
when the provider responds, so concurrent requests already in flight can take
the total past a limit. Cost estimates use the Java framework's pricing table.
Warnings go to the application's `log` subscriber.

Use `ModelAgent::tool_hooks` to inspect tool arguments before execution and
inspect success or failure afterward. A pre-hook denial becomes a tool response
that the agent can act on. Post-hooks can replace or filter successful output
before the next model call.

The hierarchical runner calls the manager to plan, passes that plan to each
worker, and calls the manager again to synthesize the worker results. In YAML,
set `process: HIERARCHICAL` and `managerAgent`. Tasks can name their worker
or let the runner select one by matching tools, then role or goal keywords.
Remaining ties without a match use the task ID for deterministic assignment.

Set `memory: true` on a YAML agent to share bounded recall across agents and
runs of the same loaded workflow. Rust agents can share an `InMemoryMemory`
through `ModelAgent::memory`. Search ranks distinct matching keywords and
breaks ties by recency. Agent-prefix search and exact-agent history are also
available. Retrieved text has a model-specific context limit. The in-memory
store evicts the oldest entry at capacity and lives for the lifetime of its owner.

Derive `schemars::JsonSchema` and `serde::Deserialize` on a result type.
Use `task.with_output_type::<T>()`, pass its `as_task()` view to the runner,
and call `read` on the matching task output. The prompt includes the derived
schema and the raw response remains available if decoding fails. For direct
model calls, `run_typed::<T>()` returns both the response and its decode result.

YAML workflows with `process: COMPOSITE` rerun the declared tasks in each
listed stage. Use `{__priorStageOutput}` to read the preceding stage's final
text. A stage can select its manager, concurrency and review criteria.
`WorkflowOutput::Composite` retains each stage's output and reports the final
stage's status. The workflow budget spans all stages.
