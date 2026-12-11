# OpenCode experiments

The hosted experiments use OpenCode 2.5.1 and explicitly select
`nvidia/z-ai/glm-5.3-flash`. The session uses the account's confirmed free
NVIDIA route. Recorded step costs were zero. The model ID identifies
a hosted alias, and the service did not report an immutable weights
revision or provider-side compute. The initial Big Pickle probe was
rejected with HTTP 429 and a 19,516-second retry window. Subsequent
trials used GLM-5.3-Flash after the explicit model change.
[Big Pickle probe](results/big-pickle-429-probe.json).
[NVIDIA endpoint](https://build.nvidia.com/z-ai/glm-5.3-flash).

## Isolation and accounting

Controlled trials launch OpenCode with `--standalone run --format json`
and a custom agent whose tool policy denies every action. Bubblewrap
mounts an empty read-only work directory and a temporary home. The
launcher passes only the selected NVIDIA API key and a fixed environment.
OpenCode retains its network connection for inference. Native builds and
candidate executions run separately in the benchmark's network-isolated
sandbox. The NVIDIA key authenticates to its provider and is absent from
the reports. A fresh directory isolates every trial. `--opencode-history`
continues its explicit session ID on subsequent repair prompts.

The adapter records the prompts, CLI events, per-step reported usage
and cost, latency, and failure category. It records empty answers as
completed model outcomes and transport failures separately. A rate
limit stops the experiment. Optional retries retain the cost of each
transmission and cover only explicit transient upstream errors without
produced text or tool activity. The host timeout kills the subprocess
group. Hosted trials do not request or report a sampling seed.
[OpenCode CLI](https://opencode.ai/docs/cli/).
[Permission rules](https://opencode.ai/docs/permissions/).

OpenCode's documented V2 server separates submission, completion, and
message retrieval. A persistent server could amortize CLI initialization
without changing the trial's session isolation. These experiments use
the standalone interface. The measured wall times include its startup
and remote request latency. Server and SDK overhead remain unmeasured.
[OpenCode API](https://opencode.ai/docs/build/api).

## Controlled generation

The five scalar tasks used one trial each and a two-attempt ceiling.
Each candidate faced 16 development cases and independent native
holdout cases. Source and named-body trials were interleaved in seeded
order. The prefix graph used the same task specifications and cases in
a separate run. The named-body and graph lanes tested development in
shared IR. The source lanes used native development builds.

| Workflow | Validated / 5 | Attempts | Input / output / reasoning tokens as reported | Total wall (s) |
| --- | ---: | ---: | ---: | ---: |
| Rust source | 5 | 5 | 1,160 / 231 / 817 | 21.79 |
| Segel source | 5 | 5 | 1,610 / 400 / 2,088 | 56.01 |
| Segel named body | 5 | 5 | 1,425 / 231 / 1,399 | 30.45 |
| Segel prefix graph | 4 | 6 | 2,799 / 295 / 5,038 | 120.47 |

The first, incomplete source pilot includes the completed request with
empty output that exposed an adapter classification bug. In the full
pilot, Segel's named-body workflow used fewer reported tokens and less
time than its whole-function source lane. Rust used the least time and
fewest tokens. One repetition and variable remote latency limit the
cost comparison. The three workflows also passed the separate byte
splice VM maintenance task on their first attempts. The VM task supplies
instruction dispatch and validates the edited helper through a complete
guest program and memory-state oracle.
[Initial pilot](results/glm-53-flash-initial-scalar.json).
[Five-task controls and trials](results/glm-53-flash-scalar.json).
[Graph trials](results/glm-53-flash-prefix-graph.json).
[VM task](results/glm-53-flash-vm.json).

The graph interval candidate used a conditional value in two let
initializers and a return. Its calculation passed all 52 native cases
when replayed after bounded codec elaboration. A fresh model request
that explicitly permitted those forms solved the task in one attempt.
The experimental codec lowers each conditional value into existing
lazy branch bodies, and limits expansion to 256 body nodes. It adds no
new surface syntax or checked core operation.
[Archived-candidate replay](results/glm-53-flash-conditional-replay.json).
[Fresh conditional trial](results/glm-53-flash-conditional.json).

## Agent experiments

The file-editing comparison uses a separate launcher, an isolated source
workspace, and permissions for its two named files. The first probe
used absolute wildcard permission rules and logged denied tools and a
timeout. The follow-up listed each allowed path. It passed clamped sum
on the first turn in both Rust and Segel, with the harness running visible
and hidden checks outside OpenCode. This is a constrained file-editing
workflow. It provides no shell access and uses external validation
between turns. Tool and token costs belong to this lane only.
[Permission probe](results/glm-53-flash-agent-permission-control.json).
[Working file-editing comparison](results/glm-53-flash-agent-files.json).

The semantic agent used OpenCode's local MCP support and three tools
for one assigned obligation. It retrieved the checked type and bindings,
filled the expression, and passed the visible tests. The harness then
passed 32 held-out native cases for the accepted snapshot. The local
MCP server receives only its fixed sketch, visible cases, and compiler
binary. The bridge supports transactional replacement after a failed
test and returns the case index, inputs, expected value, and actual
result. The archived run used three tool calls. It establishes the
integration path for one typed expression.
[Semantic agent trace](results/glm-53-flash-mcp-obligation.json).
[OpenCode MCP configuration](https://opencode.ai/docs/mcp-servers/).

## Reproduction

Use an authorized NVIDIA API key in the `NVIDIA_API_KEY` environment
variable. Select the model explicitly. `--controls-only` runs the trusted
native controls without a model call.

```sh
python3 benchmarks/llm-devcost/matched.py \
  --opencode "$(command -v opencode)" --opencode-model nvidia/z-ai/glm-5.3-flash \
  --segel target/release/segel --compiler-revision "$(git rev-parse HEAD)" \
  --workflow rust segel-source segel-session --named-body --compact-feedback \
  --context focused --opencode-history --trials 1 --attempts 2 --timeout 90 \
  --out /tmp/segel-glm.json
```

For the other lanes run `semantic_pilot.py`, `opencode_agent.py`, or
`mcp_pilot.py` in the same directory with `--opencode`, `--segel`, and
`--out`. Prefix conditionals use `--task integer_intersection
--conditional-values`. Historical Ollama and llama.cpp commands are
unchanged.

## Binary decoder project maintenance

One GLM task repaired two existing functions in separate modules using
the project MCP tools. Trusted scaffolding handles the hosted byte
stream. The model supplied only the two bodies. The first run exposed a
stale revision and a Rust-style qualified call where Segel expects the
imported name. The retry request sequence reached its 100-second deadline.
The second run committed both bodies and passed all six visible IR
cases, then hit an infrastructure failure. The build child tried to
raise a file-size limit inherited from OpenCode. The isolated control now
covers that limit and the build keeps the checked revision on a spawn
failure.

After the fix, the third run completed in four calls (context, atomic
edit, test, and build). The executable passed all 51 held-out records
against the independent Python oracle. OpenCode reported 7,624 input,
530 output, and 1,054 reasoning tokens over 24.08 s of end-to-end model
and tool time. External native validation added 11.38 ms. The prompt
specified the existing import and the revision argument after the first
run. The trial measures targeted maintenance on trusted scaffolding.

[First run](results/glm-53-flash-mcp-project-import.json) ·
[Build failure](results/glm-53-flash-mcp-project-sandbox-limit.json) ·
[Validated run](results/glm-53-flash-mcp-project-validated.json) ·
[Project setup](../../docs/opencode-project.md)
