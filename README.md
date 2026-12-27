# Ducktory Community Extensions

> Looking to install and use Ducktory? Start at the [quickstart](https://arig-si.github.io/getting-started/quickstart/). This repository holds the Extensions of its community edition.

> Found a bug or have an idea for an Extension? Open an issue in [arig-si/matara-ce](https://github.com/arig-si/matara-ce/issues). This repository does not take issues; report security problems privately through its Security tab.

An Extension is a separate program that Ducktory connects to over a WebSocket, as the [Extension protocol](https://github.com/arig-si/matara/blob/main/docs/extension-protocol.md) describes.

## Extensions

| Extension | Identifier | Command |
| --- | --- | --- |
| [ChatGPT](extensions/chatgpt) | `ai.ducktory.chatgpt` | `ducktory-chatgpt` |
| [ElevenLabs](extensions/elevenlabs) | `ai.ducktory.elevenlabs` | `ducktory-elevenlabs` |
| [GitHub](extensions/github) | `ai.ducktory.github` | `ducktory-github` |
| [Grok](extensions/grok) | `ai.ducktory.grok` | `ducktory-grok` |
| [Moli](extensions/moli) | `ai.ducktory.moli` | `ducktory-moli` |
| [OpenAI](extensions/openai) | `ai.ducktory.openai` | `ducktory-openai` |
| [Scenario](extensions/scenario) | `ai.ducktory.scenario` | `ducktory-scenario` |
| [TypeSafe AI](extensions/typesafe) | `ai.ducktory.typesafe` | `ducktory-typesafe` |

One image, `ghcr.io/arig-si/ducktory-community-extensions`, holds them all. Run one container per Extension, with the Extension's command. Each README says how to register and configure its Extension.

## Working on the Extensions

The repository is one Cargo workspace. Each folder in `extensions/` is an Extension, whose binary is named `ducktory-<folder>`. [`sdk/`](sdk) holds what Extensions share: the connection to Ducktory, storage, timers, media models, web providers, tools, the Settings card and the look of their pages.

```sh
cargo test --workspace
docker build --tag ducktory-community-extensions .
```

The image's build downloads the [Moli](extensions/moli#moli-in-the-image) browser.
