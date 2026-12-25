# Grok Extension

The Grok Extension signs a Matara installation in with one Grok subscription and generates images and videos for agents on it.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-grok` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.grok` and its own address, such as `ws://extension-grok:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

## Images and videos

It offers xAI's media models. An agent asks for a model's input, which is that of xAI's own API, and sends it as it is.

| Media model | What it does |
| --- | --- |
| `grok-imagine-image-2.0`, `grok-imagine-image` | Makes images from a prompt, or edits and combines input images |
| `grok-imagine-video-1.5`, `grok-imagine-video-1.5-lite`, `grok-imagine-video` | Makes a video from a prompt or from images |
| `grok-imagine-video/edits` | Changes an existing video |
| `grok-imagine-video/extensions` | Continues an existing video |

The inputs leave out `response_format`, `output` and `deferred`, which change how xAI hands over the result.

An input image or video is a public address, a data URL or a file in xAI's file storage. The answer to the agent has the address of each result at xAI, so the agent can edit an image or animate it in a next step.

xAI puts a result at an address that works for a short time. The Workbench's provider fetches it from there into the Workbench. The Extension waits up to 8 minutes for a video.

## Sign in and out

As an Owner, open **Settings** in Matara and choose **Sign in with Grok** on the Grok card. Choose **Continue at xAI** and approve. The page you came from then goes back to Settings, where the card shows the account.

The Extension renews the session before its access token expires. When xAI has ended the session, the card asks you to sign in again.

**Sign out** ends the session at xAI and forgets the account.
