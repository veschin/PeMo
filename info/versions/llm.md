# LLM provider (mock-llm)

The mock provider is OpenAI-compatible Chat Completions.

| Field | Value |
|---|---|
| Mock base URL | `http://mock-llm:8080/v1` |
| API dialect | `openai-completions` (OpenAI-compatible Chat Completions) |
| Auth | Bearer token; real credentials come from the environment, never stored here |
| Model id (mock default) | `pemo-chat` |

## Models

| Field | Value |
|---|---|
| Context window | `262144` |
| Max output tokens | `16384` |
| Reasoning | yes (`reasoning_content`) |
| Input | text, image |
| Tools | yes |
| Thinking | mode `effort`; efforts `low`, `high`, `xhigh`; default `low` |

## Compatibility notes

- Reasoning arrives in `reasoning_content`.
- Tool choice `auto` and `required` work.
- Chat template accepts efforts `xhigh`, `high`, `low`, `off` only.
  `medium` returns HTTP 400 and is absent from the provider config.
- Thinking controls go in `chat_template_kwargs` (`enable_thinking`,
  `reasoning_effort`).
- Compat flags: `supportsDeveloperRole=false`, `maxTokensField=max_tokens`,
  `thinkingFormat=qwen-chat-template`, `reasoningDisableMode=qwen-template-false`,
  `qwenTemplateReasoningEffort=true`, `supportsUsageInStreaming=true`.

Raw mock response: `llm-models.json`.
