# LLM provider -- llm

Seen in OMP as provider `llm`.

| Field | Value |
|---|---|
| Base URL | `http://llm.example.com/v1` |
| API dialect | `openai-completions` (OpenAI-compatible Chat Completions) |
| Auth | API key via Bearer; value from pass, not stored here |
| Host role | DGX host, own hardware |
| `owned_by` in `/v1/models` | `pemo` |
| Server `max_model_len` | `270336` |

## Models

| Field | Value |
|---|---|
| Model id | `pemo-chat` |
| Display name | `Pemo Chat` |
| Context window | `262144` |
| Max output tokens | `16384` |
| Reasoning | yes |
| Input | text, image |
| Tools | yes |
| Cost | 0 (own hardware) |
| Thinking | mode `effort`; efforts `low`, `high`, `xhigh`; default `low`; `requiresEffort=false` |

## Compatibility notes

- Reasoning arrives in `reasoning_content`.
- Tool choice `auto` and `required` work.
- The server `max_model_len` is `270336`; context window `262144` leaves room for output inside one request.
- Chat template accepts efforts `xhigh`, `high`, `low`, `off` only.
  `medium` returns HTTP 400 and is absent from the provider config.
- Thinking controls go in `chat_template_kwargs` (`enable_thinking`, `reasoning_effort`).
  The server honors `enable_thinking=false`.
- Compat flags: `supportsDeveloperRole=false`, `maxTokensField=max_tokens`,
  `thinkingFormat=qwen-chat-template`, `reasoningDisableMode=qwen-template-false`,
  `qwenTemplateReasoningEffort=true`, `supportsUsageInStreaming=true`.
- The model id the server reports cannot be renamed locally.

Live probe: `GET /v1/models` returned HTTP 200 with
`{"object":"list","data":[{"id":"pemo-chat","object":"model","created":1798062909,"owned_by":"pemo","max_model_len":270336}]}`.

Raw response: `llm-models.json`.
