# Changelog

All notable changes to ducktory-community-extensions are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). All Extensions in this repository share one version number.

## [Unreleased]

### Added

- The OpenAI Extension, `ai.ducktory.openai`: it holds an OpenAI API key, and its card on the Settings page says whether OpenAI accepts it. The image runs it with the command `ducktory-openai`. (#PR)
- The ChatGPT Extension, `ai.ducktory.chatgpt`: an Owner signs the installation in to their ChatGPT account from the Settings page. The image runs it with the command `ducktory-chatgpt`. (#2)
- The GitHub Extension, moved from [matara-ext-github](https://github.com/arig-si/matara-ext-github) with a new identifier, `ai.ducktory.github`. Delete the registration of `si.arig.matara.github`, register the new identifier, connect your GitHub App again and use the new identifier in your Stations. The image `ghcr.io/arig-si/ducktory-community-extensions` runs it with the command `ducktory-github`. (#1)
