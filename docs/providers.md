# Provider and model notes

Provider- and model-specific behaviour worth knowing before you deploy. The
general scope of the gateway is in the [README](../README.md#scope-and-limits);
what is missing on purpose or for now is in [roadmap.md](roadmap.md).

## Thinking controls

**Thinking controls retain their wire intent.** Anthropic `between_tools` passes
through; other providers treat it as off and report a degradation. Unparsed
Anthropic thinking fields (including beta controls) pass through only to
Anthropic; supply any required beta header yourself. Hidden adaptive display
omits generated Responses reasoning summaries, without inventing a default.

## Claude Code auto mode

**Claude Code auto mode supports Anthropic server-side classifier results.**
On Anthropic targets, the gateway forwards `safeguards`, protocol headers, and
original `safeguard_results` in both streaming and buffered replies. Safeguard
requests retain the client's system blocks and tool names/IDs rather than the
ordinary OAuth system/tool transformations. Eligibility and no-charge checks
still depend on Anthropic's rollout for the upstream credential/model; routing
to another provider does not supply them. This is not a byte-transparent proxy:
gateway policies and other request normalization still apply.
After deploying this version, start a **new Claude Code session** and check
`/status` → **Auto mode server: Enabled**. If the upstream is not eligible,
`CLAUDE_CODE_AUTO_MODE_SERVER=0` before starting Claude Code uses its separate
classifier calls instead; these remain billed as token usage. See
[Anthropic's notice guide](https://code.claude.com/docs/en/auto-mode-classifier-billing).

## Claude `schema_enforcement_failed`

Claude Opus 5.6 and Sonnet 5.6 can end a structured-output or strict-tool reply
with the stop reason `schema_enforcement_failed`: the output did not satisfy the
schema. It is a completed, billed 200, logged as a success. The content may be
empty or cut short, so the client must discard it. **The gateway does not
resend the request**, fail over or penalise the credential; resending is the
client's choice, and is billed again.

| Client API | What it sees |
|---|---|
| Anthropic Messages | `stop_reason: "schema_enforcement_failed"` |
| Chat Completions | `finish_reason: "length"`, as Anthropic's own OpenAI-compatible endpoint |
| Responses | `status: "incomplete"`, `incomplete_details.reason: "max_output_tokens"` |

**Run none of the reply's tool calls**, including ones that completed before the
failure; how a cut call looks to each client is in the next section. A Responses
client that runs calls as each `output_item.done` arrives may already have run an
earlier one. A guardrail classifier reply that ends this way never admits.

## Replies cut off inside a tool call

A reply can stop in the middle of a tool call's arguments: at the output limit,
at the context window (Claude's `model_context_window_exceeded`, which Chat sees
as `length` and Responses as `max_output_tokens`), at a stop sequence, at a
refusal or content filter, at an upstream error or at a disconnect. When the
upstream reports it, the gateway does not present such a call as one to run:

| Client API | Streaming | Buffered |
|---|---|---|
| Responses | no `output_item.done`, absent from the final `output` | left out |
| Chat Completions | the fragments were already sent: check `finish_reason` first | left out |
| Anthropic Messages | passed through as received: check `stop_reason` first | kept, with `{}` for unfinished input (left out under `schema_enforcement_failed` if it never ended): check `stop_reason` first |

Calls that were complete before the cut are delivered as usual, with one
exception: a last call that takes no arguments and was sent with none looks the
same as one cut before its first argument, so Responses and buffered Chat leave
it out.

Two cut calls are not recognised, and reach the client as finished ones:

- **A stop sequence on any provider but Anthropic.** The others report it as an
  ordinary `stop`.
- **An earlier parallel call.** Only the last call started is checked.

An SDK helper that rebuilds a Responses reply from the stream may still list the
cut call, as `in_progress`; do not run it. Anthropic's own buffered replies leave out a
`strict` call that was cut, where the gateway keeps it. If replies often end this
way, raise the request's or the target's output limit.

## OpenAI OAuth (ChatGPT) presents as Codex

**An OpenAI OAuth (ChatGPT) target presents itself as Codex, and answers like
it.** Requests on that leg follow Codex 0.178.0's captured TUI shape, which
changes model behaviour for every client routed there, Claude Code included:
one tool call per turn (`parallel_tool_calls: false`), terser answers
(`text.verbosity: "low"`), a request that names no reasoning effort —
including adaptive thinking with no effort — runs at the model's Codex catalog
default (`low` or `medium`) rather than `medium`, and requests that do not
suppress reasoning or display also ask for `reasoning.summary: "auto"` with
`stream_options.reasoning_summary_delivery: "sequential_cutoff"`. A client's
own `text`, `reasoning`, `stream_options` or tool choice still wins field by
field. OpenAI API-key targets
are unaffected. Credentials connected before this pick up their per-credential
identity on their next token refresh. Details:
[the fingerprint design](superpowers/specs/2026-10-16-codex-0163-fingerprint-design.md).

## GPT-6.3 Astra and GPT-6.2 Sol / Astra

**GPT-6.3 Astra**, **GPT-6.2 Sol**, and **GPT-6.2 Astra** are available for OpenAI API keys and ChatGPT OAuth.
The existing default model is unchanged. API input caps are 922K; OAuth uses
Codex's defaults, 500K for Sol and 272K for Astra (128K output on both legs).
Catalog prices are the short-context tier: above 272K input, input/cache rates
double and output is 1.5× for the whole request. Adjust saved target prices if
routinely using the long tier.

## Pricing a flat per-target rate cannot express

Several providers price in ways a flat per-target rate cannot express:

- **OpenAI** (GPT-5.6 and GPT-6.x): long-context rates above 272K input (see above), plus the 12-hour cache-write tier (`cacheWrite1h` is left `0`).
- **Anthropic** (`claude-haiku-5-5`): higher tier above 100K prompt tokens ($0.50 / $2.50 vs. $0.10 / $0.50).
- **xAI** (Grok): long-context rates at or above 200K prompt tokens (2× standard).
- **Kimi** (K3 / K3.1 Pro): Chat Completions reports a single `cache_write_tokens` counter without a 5m/1h TTL split, so all Kimi cache writes price at `cacheWrite5m` even when a 1h TTL is requested.
- **Meta** (Muse): `muse-ember-1.0` long-context tier above 200K input tokens, and subscription-only `muse-wonder-full-1.0` (unpriced, recorded as `0`).
- **Kilo**: `kilo-auto/*` routers choose the upstream model per request (unpriced, recorded as `0`).

## Qoder provider

Served by the Rust gateway. Experimental Qoder global account login,
server-derived models and native streaming are available without installing
its CLI. The model catalog is dynamic: the OAuth flow stores the account's
`providerData.modelCatalog` snapshot, which the console merges into the
catalog. See [Qoder setup and limitations](qoder.md).
Live account compatibility is not yet verified; unknown prices are not free usage.
