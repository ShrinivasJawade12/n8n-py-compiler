# n8n2py gap report — n8n 2.50.11

Generated 2026-12-14 10:40 UTC by `python tools/n8n_sync.py`. Do not edit by hand.

- Node types n8n ships: 573
- Node types n8n2py converts: 45
- Supported types with newer n8n versions: 3
- Ranking: template usage survey

## Changes since the last sync

- none

## 1. Newer versions of nodes we already convert (do these first: existing workflows break)

| Node type | We support | n8n versions | Missing | Templates |
|---|---|---|---|---|
| `@n8n/n8n-nodes-langchain.lmChatAzureOpenAi` | 1.0–1.0 | 1, 1.1 | 1.1 |  |
| `@n8n/n8n-nodes-langchain.lmChatDeepSeek` | 1.0–1.0 | 1, 1.1 | 1.1 |  |
| `@n8n/n8n-nodes-langchain.lmChatGoogleGemini` | 1.0–1.0 | 1, 1.1, 1.2 | 1.1, 1.2 |  |

## 2. Node types not converted yet (ranked)

| # | Node type | Versions | Credentials | Templates |
|---|---|---|---|---|
| 1 | `n8n-nodes-base.executeWorkflowTrigger` (Execute Workflow Trigger) | 1, 1.1, 1.2, 1.3 | — | 67 |
| 2 | `n8n-nodes-base.aggregate` (Aggregate) | 1 | — | 65 |
| 3 | `n8n-nodes-base.telegramTrigger` (Telegram Trigger) | 1, 1.1, 1.2, 1.3, 1.4, 1.5 | telegramApi | 57 |
| 4 | `n8n-nodes-base.extractFromFile` (Extract from File) | 1, 1.1, 1.2 | — | 50 |
| 5 | `n8n-nodes-base.formTrigger` (n8n Form Trigger) | 1, 2, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 2.8 | httpBasicAuth | 43 |
| 6 | `@n8n/n8n-nodes-langchain.documentDefaultDataLoader` (Default Data Loader) | 1, 1.1 | — | 42 |
| 7 | `@n8n/n8n-nodes-langchain.textSplitterRecursiveCharacterTextSplitter` (Recursive Character Text Splitter) | 1 | — | 36 |
| 8 | `n8n-nodes-base.openAi` (OpenAI) | 1, 1.1 | openAiApi | 32 |
| 9 | `n8n-nodes-base.respondToWebhook` (Respond to Webhook) | 1, 1.1, 1.2, 1.3, 1.4, 1.5 | jwtAuth | 27 |
| 10 | `n8n-nodes-base.html` (HTML) | 1, 1.1, 1.2, 1.3 | — | 26 |
| 11 | `@n8n/n8n-nodes-langchain.embeddingsOpenAi` (Embeddings OpenAI) | 1, 1.1, 1.2 | openAiApi | 24 |
| 12 | `n8n-nodes-base.limit` (Limit) | 1 | — | 23 |
| 13 | `n8n-nodes-base.convertToFile` (Convert to File) | 1, 1.1, 1.2 | — | 22 |
| 14 | `n8n-nodes-base.markdown` (Markdown) | 1 | — | 22 |
| 15 | `n8n-nodes-base.googleDriveTrigger` (Google Drive Trigger) | 1 | googleApi, googleDriveOAuth2Api | 21 |
| 16 | `n8n-nodes-base.readWriteFile` (Read/Write Files from Disk) | 1, 1.1 | — | 18 |
| 17 | `@n8n/n8n-nodes-langchain.chainSummarization` (Summarization Chain) | 1, 2, 2.1 | — | 18 |
| 18 | `n8n-nodes-base.linkedIn` (LinkedIn) | 1 | linkedInCommunityManagementOAuth2Api, linkedInOAuth2Api | 15 |
| 19 | `n8n-nodes-base.gmailTrigger` (Gmail Trigger) | 1, 1.1, 1.2, 1.3, 1.4 | gmailOAuth2, googleApi | 14 |
| 20 | `@n8n/n8n-nodes-langchain.toolWorkflow` (Call n8n Workflow Tool) | 1, 1.1, 1.2, 1.3, 2, 2.1, 2.2 | — | 14 |
| 21 | `@n8n/n8n-nodes-langchain.vectorStoreQdrant` (Qdrant Vector Store) | 1, 1.1, 1.2, 1.3, 1.4 | qdrantApi | 14 |
| 22 | `n8n-nodes-base.stickyNote` (Sticky Note) | 1 | — | 14 |
| 23 | `n8n-nodes-base.whatsApp` (WhatsApp Business Cloud) | 1, 1.1 | whatsAppApi | 14 |
| 24 | `n8n-nodes-base.form` (n8n Form) | 1, 2.3, 2.4, 2.5, 2.6 | — | 13 |
| 25 | `n8n-nodes-base.sort` (Sort) | 1 | — | 13 |
| 26 | `n8n-nodes-base.airtable` (Airtable) | 1, 2, 2.1, 2.2 | airtableApi, airtableOAuth2Api, airtableTokenApi | 13 |
| 27 | `n8n-nodes-base.editImage` (Edit Image) | 1, 1.1, 2 | — | 13 |
| 28 | `n8n-nodes-base.googleDocs` (Google Docs) | 1, 2 | googleApi, googleDocsOAuth2Api | 13 |
| 29 | `n8n-nodes-base.wordpress` (Wordpress) | 1 | wordpressApi, wordpressOAuth2Api | 13 |
| 30 | `@n8n/n8n-nodes-langchain.code` (LangChain Code) | 1 | — | 12 |
| 31 | `n8n-nodes-base.emailReadImap` (Email Trigger (IMAP)) | 1, 2, 2.1, 2.2 | imap |  |
| 32 | `n8n-nodes-base.errorTrigger` (Error Trigger) | 1 | — |  |
| 33 | `n8n-nodes-base.compareDatasets` (Compare Datasets) | 1, 2, 2.1, 2.2, 2.3 | — |  |
| 34 | `n8n-nodes-base.crypto` (Crypto) | 1, 2 | crypto |  |
| 35 | `n8n-nodes-base.dateTime` (Date & Time) | 1, 2 | — |  |
| 36 | `n8n-nodes-base.executeCommand` (Execute Command) | 1 | — |  |
| 37 | `n8n-nodes-base.executeWorkflow` (Execute Sub-workflow) | 1, 1.1, 1.2, 1.3, 1.4 | — |  |
| 38 | `n8n-nodes-base.executionData` (Execution Data) | 1, 1.1 | — |  |
| 39 | `n8n-nodes-base.ftp` (FTP) | 1, 1.1 | ftp, sftp |  |
| 40 | `n8n-nodes-base.itemLists` (Item Lists) | 1, 2, 2.1, 2.2, 3, 3.1 | — |  |
| 41 | `n8n-nodes-base.jwt` (JWT) | 1 | jwtAuth |  |
| 42 | `n8n-nodes-base.mongoDb` (MongoDB) | 1, 1.1, 1.2, 1.3, 1.4, 1.5 | mongoDb |  |
| 43 | `n8n-nodes-base.mySql` (MySQL) | 1, 2, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6 | mySql |  |
| 44 | `n8n-nodes-base.n8n` (n8n) | 1 | n8nApi |  |
| 45 | `n8n-nodes-base.postgres` (Postgres) | 1, 2, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 2.8, 2.9 | postgres |  |
| 46 | `n8n-nodes-base.redis` (Redis) | 1 | redis |  |
| 47 | `n8n-nodes-base.removeDuplicates` (Remove Duplicates) | 1, 1.1, 2 | — |  |
| 48 | `n8n-nodes-base.renameKeys` (Rename Keys) | 1 | — |  |
| 49 | `n8n-nodes-base.rssFeedRead` (RSS Read) | 1, 1.1, 1.2 | — |  |
| 50 | `n8n-nodes-base.ssh` (SSH) | 1 | sshPassword, sshPrivateKey |  |
| 51 | `n8n-nodes-base.summarize` (Summarize) | 1, 1.1 | — |  |
| 52 | `n8n-nodes-base.xml` (XML) | 1 | — |  |
| 53 | `@n8n/n8n-nodes-langchain.manualChatTrigger` (Manual Chat Trigger) | 1, 1.1 | — |  |
| 54 | `@n8n/n8n-nodes-langchain.mcpTrigger` (MCP Server Trigger) | 1, 1.1, 2, 2.1 | httpBearerAuth, httpHeaderAuth |  |
| 55 | `@n8n/n8n-nodes-langchain.microsoftAgent365Trigger` (Microsoft Agent 365 Trigger) | 1, 1.1 | microsoftAgent365Api |  |
| 56 | `n8n-nodes-base.activeCampaignTrigger` (ActiveCampaign Trigger) | 1 | activeCampaignApi |  |
| 57 | `n8n-nodes-base.acuitySchedulingTrigger` (Acuity Scheduling Trigger) | 1 | acuitySchedulingApi, acuitySchedulingOAuth2Api |  |
| 58 | `n8n-nodes-base.affinityTrigger` (Affinity Trigger) | 1 | affinityApi |  |
| 59 | `n8n-nodes-base.airtableTrigger` (Airtable Trigger) | 1 | airtableApi, airtableOAuth2Api, airtableTokenApi |  |
| 60 | `n8n-nodes-base.amqpTrigger` (AMQP Trigger) | 1 | amqp |  |
| … | 468 more in state.json | | | |

## How to work this list

Follow `AGENTS.md` → *Self-update loop*. One gap per change; every change ships with tests.
