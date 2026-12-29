# Changelog

All notable changes to ducktory-community-extensions are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). All Extensions in this repository share one version number.

## [Unreleased]

### Fixed

- Put a web page over 4,000 bytes into a file, so agents read all of it (#26)

### Changed

- Move files through Matara's object storage (#29)
- **Upgrading:** the ChatGPT Extension needs `MATARA_LOCAL_PORT`, the port where Ducktory answers on `http://127.0.0.1`. Its sign-in now works at any address of Ducktory, HTTPS included. (#17)
- Sign-in with ChatGPT works at any local address of Ducktory, such as `<name>.localhost`. (#10)
- The pages that Extensions serve themselves look like the Settings page and say Ducktory. (#4)
- **Sign out** on the ChatGPT card signs out at once and returns to the Settings page. (#4)

### Added

- Let agents search X with the `x_search` tool of the Grok Extension (#23)
- Let an Extension bring its own tools to agents (#27)
- Let agents ask Jev with the TypeSafe AI Extension (#25)
- Let Extensions offer decision models to agents (#28)
- Let agents read web pages with the Moli Extension (#24)
- Agents can search the web with OpenAI: the OpenAI Extension offers the web search provider `openai` once an Owner adds its API key. (#22)
- Let agents search the web with the ChatGPT plan (#21)
- Agents can search the web with a Grok subscription: the Grok Extension offers the web provider `grok`, which answers with xAI's text and the pages it came from. (#20)
- An Extension built on the SDK can offer agents web search and page reading with `list_web_providers`, `search_web` and `fetch_web_page`. (#19)
- The Scenario Extension, `ai.ducktory.scenario`: agents generate with Scenario's models, and with the models and workflows of the account whose API key an Owner adds on the Settings page. The image runs it with the command `ducktory-scenario`. (#14)
- The ElevenLabs Extension, `ai.ducktory.elevenlabs`: agents make speech, dialogue, sound effects and music with ElevenLabs's models and the account's own voices, on the API key an Owner adds on the Settings page. The image runs it with the command `ducktory-elevenlabs`. (#13)
- An Extension built on the SDK can put a file it holds into a Workbench with `write_data`. (#13)
- Agents can use the models of the ChatGPT plan: a Station's Ducktory Harness names `inference: ai.ducktory.chatgpt`. (#8)
- Agents can use the chat models of a Grok subscription: a Station's Ducktory Harness names `inference: ai.ducktory.grok`. (#11)
- An Extension built on the SDK can give agents their model with `get_inference`. (#8)
- The Grok Extension, `ai.ducktory.grok`: an Owner signs the installation in with their Grok subscription from the Settings page, and agents generate and edit images and videos with xAI's models on it, each with its full input. The image runs it with the command `ducktory-grok`. (#5, #9)
- The OpenAI Extension, `ai.ducktory.openai`: agents generate images with OpenAI's models and all their options, on the API key an Owner adds on the Settings page. The image runs it with the command `ducktory-openai`. (#6, #9)
- The ChatGPT Extension, `ai.ducktory.chatgpt`: an Owner signs the installation in to their ChatGPT account from the Settings page. The image runs it with the command `ducktory-chatgpt`. (#2)
- The GitHub Extension, moved from [matara-ext-github](https://github.com/arig-si/matara-ext-github) with a new identifier, `ai.ducktory.github`. Delete the registration of `si.arig.matara.github`, register the new identifier, connect your GitHub App again and use the new identifier in your Stations. The image `ghcr.io/arig-si/ducktory-community-extensions` runs it with the command `ducktory-github`. (#1)
