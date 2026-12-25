# Grok Extension

The Grok Extension signs a Matara installation in with one Grok subscription and generates images for agents on it.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-grok` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.grok` and its own address, such as `ws://extension-grok:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

## Images

It offers two of xAI's image models:

| Model | Aspect ratios | Resolutions |
| --- | --- | --- |
| `grok-imagine-image` | `1:1`, `3:4`, `4:3`, `9:16`, `16:9`, `2:3`, `3:2`, `9:19.5`, `19.5:9`, `9:20`, `20:9`, `1:2`, `2:1` | `1k`, `2k` |
| `grok-imagine-image-2.0` | the same, `21:9` and `5:2` | `1k`, `2k` |

xAI puts an image at an address that works for a short time. The Workbench's provider fetches it from there into the Workbench.

## Sign in and out

As an Owner, open **Settings** in Matara and choose **Sign in with Grok** on the Grok card. The page shows a code. Open xAI from it, in this browser or another one, check the code and approve. The page then goes back to Settings, where the card shows the account.

The Extension renews the session before its access token expires. When xAI has ended the session, the card asks you to sign in again.

**Sign out** ends the session at xAI and forgets the account.
