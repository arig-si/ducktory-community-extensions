# OpenAI Extension

The OpenAI Extension holds the API key of one OpenAI account, and generates images and searches the web with it for agents.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

It is separate from the [ChatGPT Extension](../chatgpt): OpenAI bills an API key by use, apart from a ChatGPT plan, and does not generate images on a ChatGPT sign-in.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-openai` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.openai` and its own address, such as `ws://extension-openai:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

## Add an API key

As an Owner, open **Settings** in Matara and choose **Add API key** on the OpenAI card. Paste a key from [OpenAI's platform](https://platform.openai.com/api-keys). The Extension asks OpenAI whether it accepts the key, and Matara stores it as a secret. No page shows it again.

**Remove key** makes Matara forget the key. It stays valid at OpenAI until you delete it there.

## Generate images

With a key, agents find OpenAI's models `gpt-image-2.6-sunburst`, `gpt-image-2.6-flare`, `gpt-image-2.5-sunburst` and `gpt-image-2.5-flare`. They write the input of [OpenAI's image generation](https://developers.openai.com/api/reference/resources/images/methods/generate) themselves: size, quality, background, output format and the rest. OpenAI gives GIF and SVG output to some projects only, and may ask you to verify your organization before it generates images. When it refuses, the agent reads OpenAI's reason.

The images go into the Workbench through a command there, which needs `sh` and `base64`.

## Search the web

With a key, agents find the web search provider `openai`. It searches with [the web search tool of OpenAI's Responses API](https://developers.openai.com/api/docs/guides/tools-web-search) on `gpt-6-luna`. The agent reads what OpenAI wrote, the pages it cites and the other pages it consulted. OpenAI bills each search to the key: about one US cent, plus the tokens. The provider does not read single pages.
