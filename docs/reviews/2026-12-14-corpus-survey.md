# Accuracy survey on real workflows, and other repositories (2026-12-14)

Goal (from the user): search for more repositories and use them to increase the tool's accuracy.

## 1. Other repositories found

Besides the four compared earlier (nCode, c4snipes/n8n-transpiler, TheDistanceHQ/n8n-to-code,
francofuji), a search found these. Star counts and licences were checked only where marked.

| Project | Language / licence | What it is | Useful for us |
|---|---|---|---|
| EtienneLescot/n8n-as-code | TS / MIT | Workflows as code for AI agents. Claims schemas for 537 nodes. | A possible source of node parameter schemas (provenance to check) |
| rogeriomaciel/n8n-to-fastify | TS / MIT | Ahead-of-time compiler from n8n to Fastify | The closest design to ours (deterministic); small project |
| Stackbilt-dev/n8n-transpiler | TS / unspecified | n8n to Cloudflare Workers | Node-mapping ideas |
| czlonkowski/n8n-mcp | TS / MIT (unverified) | Node database extracted from n8n packages | A model for extracting parameter schemas |
| utterstep/n8n-transpiler, biotechmahyar/n8n-transpiler | — | Small or unfinished | None |

None of them reimplements n8n's expression evaluator outside n8n. n8n's own
`packages/workflow` remains the reference.

## 2. Real-workflow corpora used (local test data only, not stored in this repo)

| Corpus | Licence | Size | Finding |
|---|---|---|---|
| github.com/Zie619/n8n-workflows | MIT | 2,066 workflows | **Mostly broken**: 1,306 have connections pointing to nodes that don't exist (keyed by id, or to removed nodes). It is not usable as a measure of accuracy. |
| api.n8n.io public templates | n8n terms (not redistributed) | 600 most-viewed fetched | Real exports, used as the accuracy benchmark |

Tool: `cargo run --release --example corpus_survey -- <dir> [report.json]`. It compiles each
workflow in memory and ranks the blockers.

**Bug found and fixed by the survey.** A workflow whose broken connections cut most nodes off
compiled to "success", because n8n never runs unreachable nodes. Now:
- any error diagnostic (such as a connection to an unknown node) makes the status at best `partial`;
- the report states how many source nodes are not in the generated code.

On the broken corpus this turned a false "51% convertible" into the honest 0%.

## 3. Result on 600 real, popular n8n templates

**Fully convertible today: 5 of 600 (0.8%).** No crashes. 30 files had parse errors
(non-standard JSON shapes).

What blocks them, by number of workflows affected:

| Blocker | Workflows | Kind |
|---|---|---|
| Code node with JavaScript statements | 203 | Phase 6 (planned) |
| AI / LangChain nodes (agent, chatTrigger, openAi, chainLlm, informationExtractor, …) | 194+84+60+53+… | Calls LLM APIs at runtime (decision needed) |
| Google Sheets, Google Drive, Gmail, Telegram, Airtable, Notion, Slack, … | 30–80 each | Per-service integrations |
| Aggregate, Limit, HTML, Extract From File, Convert To File, Date & Time, Remove Duplicates | 20–65 each | Core data nodes (deterministic, small to medium) |
| Respond to Webhook (and Webhook "responseNode" mode) | 26+31 | Core |
| Execute Workflow / Execute Workflow Trigger (sub-workflows) | 43+24 | Core |
| Form Trigger, Telegram/Drive/Gmail triggers | 20–43 each | Triggers |
| HTTP multipart body | 25 | Core |
| Untranslatable expressions (`$if`, `$ifEmpty`, `$jmespath`, regex literals, statement blocks / IIFEs, `new Set`) | 53 | Expression translator |

Most-used node types across the 600: httpRequest 855, set 812, code 587, if 334, googleSheets 314,
lmChatOpenAi 304, agent 280, manualTrigger 203, telegram 187, openAi 168, wait 157, splitOut 147,
merge 141, googleDrive 134, scheduleTrigger 127, gmail 118.

## 4. What raises accuracy most, in order (all deterministic)

1. **Code node JavaScript statements** (Phase 6). This is the largest single blocker: 34% of templates.
2. **Core data nodes**: Aggregate, Limit, Remove Duplicates, Sort, Summarize, Date & Time, HTML,
   Extract From File / Convert To File, plus HTTP multipart.
3. **Respond to Webhook + responseNode mode, and Execute Workflow (sub-workflows)**.
4. **Expression additions**: `$if`, `$ifEmpty`, `$jmespath`, regex literals, `new Set/Array`, and
   n8n's data extension methods.
5. **Integrations**, by frequency: Google Sheets, Telegram, Google Drive, Gmail, Airtable, Notion,
   Slack, Redis, email.
6. **AI nodes** (about 40% of popular templates use them). The generated code would call OpenAI,
   Gemini or other model APIs at runtime, exactly as the n8n workflow does. The compiler itself
   stays AI-free. This needs the user's decision, because of the "no AI" rule.
7. **Parameter schemas per node version**, extracted from n8n's node definitions at build time, for
   exact default values (exports omit parameters that equal their default). n8n's Sustainable Use
   Licence needs checking before any derived table is shipped.
8. **Differential testing against a real n8n** (Phase 7): run each corpus workflow in n8n with mocked
   services and compare item-for-item.

The survey should be re-run after each step; the percentage of the 600 is the accuracy metric.
