# ChatGPT Extension

The ChatGPT Extension signs a Matara installation in to one ChatGPT account, keeps the session fresh and lets agents use the models of that account's plan and search the web with it.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

## Who may use it

The sign-in is [OpenAI's offer for open-source and locally hosted apps](https://developers.openai.com/siwc/token-sharing-open-source), for [eligible ChatGPT Plus and Pro accounts](https://developers.openai.com/siwc). For a paid or remotely hosted app, OpenAI asks you to fill in its [interest form](https://openai.com/form/sign-in-with-chatgpt-interest/).

The account is for this installation's one owner and must not be shared with other people: OpenAI's [Terms of Use](https://openai.com/policies/row-terms-of-use/) forbid making your account available to anyone else.

The owner's browser and Matara must be on the same machine. OpenAI sends the browser back to `127.0.0.1` only, where the Extension's one public route moves it on to Matara's address.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-chatgpt` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.chatgpt` and its own address, such as `ws://extension-chatgpt:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

Set `MATARA_LOCAL_PORT` to the port where Matara answers on `http://127.0.0.1`. OpenAI sends the browser back there. The Extension does not start without it.

## Sign in and out

As an Owner, open **Settings** in Matara and choose **Sign in with ChatGPT** on the ChatGPT card. Approve Ducktory at OpenAI, with permission to use your plan. The browser comes back to the Settings page, where the card shows the account.

The Extension renews the session every hour. OpenAI ends a session that was not renewed for 30 days, and you can end it in ChatGPT's settings. The card then asks you to sign in again, with the same account.

**Sign out** ends the session at OpenAI and forgets the account. Sign out first to use another account.

## Run agents on the plan

Name the Extension and a model in the settings of a Station's Ducktory Harness:

```yaml
worker:
  llm:
    harness:
      ducktory: { model: gpt-6-luna, inference: ai.ducktory.chatgpt }
```

Without `model` the agent uses the first one the plan lists. A model the plan does not offer stops the Work Item with a Blocker that lists those it does.

The agent never sees the account's tokens. It gets a key that works for its Work Item only, until the Work Item is accepted or cancelled, and calls the model through Matara and this Extension. **Sign out** stops every agent's calls too.

A Work Item's cost is counted at OpenAI's API prices, although the plan is not billed per token. A model whose price this Extension does not know costs nothing in Matara.

## Search the web

While the owner is signed in, the Extension offers the web search provider `chatgpt`. It runs OpenAI's web search on the plan, with the first model the plan lists, and gives the agent the written answer and its sources. Searches count toward the plan's usage. It does not read single pages.
