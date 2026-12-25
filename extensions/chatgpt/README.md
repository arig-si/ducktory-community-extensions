# ChatGPT Extension

The ChatGPT Extension signs a Matara installation in to one ChatGPT account and keeps the session fresh. It does not run agents on that account yet.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

## Who may use it

The sign-in is [OpenAI's offer for open-source and locally hosted apps](https://developers.openai.com/siwc/token-sharing-open-source), for [eligible ChatGPT Plus and Pro accounts](https://developers.openai.com/siwc). For a paid or remotely hosted app, OpenAI asks you to fill in its [interest form](https://openai.com/form/sign-in-with-chatgpt-interest/).

The account is for this installation's one owner and must not be shared with other people: OpenAI's [Terms of Use](https://openai.com/policies/row-terms-of-use/) forbid making your account available to anyone else.

The owner's browser and Matara must be on the same machine. OpenAI sends the browser back to `127.0.0.1` only, where the Extension waits for it.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-chatgpt` on a private network reachable from your Matara server. Matara connects to container port `8080`, which needs no published port. Publish the callback port on `127.0.0.1` only, under the same number: `--publish 127.0.0.1:14155:14155`.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.chatgpt` and its own address, such as `ws://extension-chatgpt:8080/matara`.

| Variable | Value |
| --- | --- |
| `MATARA_EXTENSION_KEY` | The registration response's `data.key`. |
| `MATARA_CHATGPT_CALLBACK_PORT` | The callback port, `14155` when left out. |

## Sign in and out

As an Owner, open **Settings** in Matara and choose **Sign in with ChatGPT** on the ChatGPT card. Approve Ducktory at OpenAI, with permission to use your plan. The browser comes back to the Settings page, where the card shows the account.

The Extension renews the session every hour. OpenAI ends a session that was not renewed for 30 days, and you can end it in ChatGPT's settings. The card then asks you to sign in again, with the same account.

**Sign out** ends the session at OpenAI and forgets the account. Sign out first to use another account.
