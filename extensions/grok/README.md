# Grok Extension

The Grok Extension signs a Matara installation in with one Grok subscription and lets agents use its models, for their own thinking, to search the web and X, and to make images and videos.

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

## Web search

While an account is signed in, it offers the web provider `grok`, which searches and does not fetch pages. xAI searches the web with its newest model on the subscription and writes an answer. The agent gets that text and the pages it came from, the cited ones first. xAI gives no page titles or snippets, so a result's title is mostly its address.

## X search

While an account is signed in, it offers agents the tool `x_search`, which they see as `grok__x_search`. xAI searches the posts on X with its newest model on the subscription. The agent gets the written answer and the addresses of the posts it came from.

| Argument | |
| --- | --- |
| `query` | What to look up |
| `allowed_x_handles` | Only posts from these handles, at most 20 |
| `excluded_x_handles` | No posts from these handles, at most 20; not together with `allowed_x_handles` |
| `from_date`, `to_date` | The dates to search, as `YYYY-MM-DD` |

## Sign in and out

As an Owner, open **Settings** in Matara and choose **Sign in with Grok** on the Grok card. Choose **Continue at xAI** and approve. The page you came from then goes back to Settings, where the card shows the account.

The Extension renews the session before its access token expires. When xAI has ended the session, the card asks you to sign in again.

**Sign out** ends the session at xAI and forgets the account.

## Run agents on the subscription

Name the Extension and a model in the settings of a Station's Ducktory Harness:

```yaml
worker:
  llm:
    harness:
      ducktory: { model: grok-4.7, inference: ai.ducktory.grok }
```

Without `model` the agent uses the newest one. A model the subscription does not offer stops the Work Item with a Blocker that lists those it does.

The agent never sees the account's tokens. It gets a key that works for its Work Item only, until the Work Item is accepted or cancelled, and calls the model through Matara and this Extension. **Sign out** stops every agent's calls too.

A Work Item's cost is counted at the prices xAI lists for its API. xAI doubles them for a call with 200,000 input tokens or more, which the cost in Matara leaves out.
