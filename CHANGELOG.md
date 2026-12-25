# Changelog

All notable changes to ducktory-community-extensions are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). All Extensions in this repository share one version number.

## [Unreleased]

### Changed

- Sign-in with ChatGPT works at any local address of Ducktory, such as `<name>.localhost`. (#10)
- The pages that Extensions serve themselves look like the Settings page and say Ducktory. (#4)
- **Sign out** on the ChatGPT card signs out at once and returns to the Settings page. (#4)

### Added

- The Grok Extension, `ai.ducktory.grok`: an Owner signs the installation in with their Grok subscription from the Settings page, and agents generate images with xAI's models on it. The image runs it with the command `ducktory-grok`. (#5)
- The OpenAI Extension, `ai.ducktory.openai`: agents generate images with OpenAI's models on the API key an Owner adds on the Settings page. The image runs it with the command `ducktory-openai`. (#6)
- The ChatGPT Extension, `ai.ducktory.chatgpt`: an Owner signs the installation in to their ChatGPT account from the Settings page. The image runs it with the command `ducktory-chatgpt`. (#2)
- The GitHub Extension, moved from [matara-ext-github](https://github.com/arig-si/matara-ext-github) with a new identifier, `ai.ducktory.github`. Delete the registration of `si.arig.matara.github`, register the new identifier, connect your GitHub App again and use the new identifier in your Stations. The image `ghcr.io/arig-si/ducktory-community-extensions` runs it with the command `ducktory-github`. (#1)
