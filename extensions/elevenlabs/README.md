# ElevenLabs Extension

The ElevenLabs Extension holds the API key of one ElevenLabs account and makes audio with it for agents.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-elevenlabs` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.elevenlabs` and its own address, such as `ws://extension-elevenlabs:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

## Add an API key

As an Owner, open **Settings** in Matara and choose **Add API key** on the ElevenLabs card. Paste a key from [ElevenLabs's settings](https://elevenlabs.io/app/settings/api-keys). The Extension asks ElevenLabs whether it accepts the key, and Matara stores it as a secret. No page shows it again.

A key can be restricted at ElevenLabs. It needs access to what your agents make, and to reading voices for agents to find them.

**Remove key** makes Matara forget the key. It stays valid at ElevenLabs until you delete it there.

## Make audio

| Media model | What it makes |
| --- | --- |
| `eleven_v4`, `eleven_v4_turbo`, `eleven_v3`, `eleven_multilingual_v2`, `eleven_flash_v2_5` | [Speech](https://elevenlabs.io/docs/api-reference/text-to-speech/convert) in one voice |
| `eleven_v4/text-to-dialogue`, `eleven_v3/text-to-dialogue` | [A conversation](https://elevenlabs.io/docs/api-reference/text-to-dialogue/convert) between several voices |
| `eleven_text_to_sound_v3` | [Sound effects](https://elevenlabs.io/docs/api-reference/text-to-sound-effects/convert) |
| `music_v2_5`, `music_v2` | [Music](https://elevenlabs.io/docs/api-reference/music/compose) |

Agents write the input of ElevenLabs's own API themselves. When they ask for the input of a model that speaks, it names the voices the account has at that moment, its own cloned ones first, and the sound filters, rooms and background noises that ElevenLabs offers. When ElevenLabs refuses, the agent reads its reason.

The audio goes into the Workbench through a command there, which needs `sh` and `base64`.
