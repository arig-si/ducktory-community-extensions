# OpenAI Extension

The OpenAI Extension holds the API key of one OpenAI account and generates images with it for agents.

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

Agents can use OpenAI's models `gpt-image-2.6-flare`, `gpt-image-2.6-sunburst`, `gpt-image-2.5-flare` and `gpt-image-2.5-sunburst`, at 1K, 2K and 4K and in aspect ratios from 1:3 to 3:1. Without either option OpenAI chooses the size. OpenAI calls sizes above 2560x1440 experimental for its 2.5 models, and may ask you to verify your organization before it generates images.

The image goes into the Workbench through a command there, which needs `sh` and `base64`.
