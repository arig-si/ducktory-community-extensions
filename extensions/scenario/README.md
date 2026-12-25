# Scenario Extension

The Scenario Extension holds an API key of one [Scenario](https://www.scenario.com) account and generates media with it for agents, the account's own trained models included.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-scenario` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.scenario` and its own address, such as `ws://extension-scenario:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

## Add an API key

As an Owner, open **Settings** in Matara and choose **Add API key** on the Scenario card. Paste the API key and its secret from [Scenario's settings](https://app.scenario.com), under **API Keys**. The Extension asks Scenario whether it accepts them, and Matara stores them as a secret. No page shows them again. The card names the key's project when the key has only one.

**Remove key** makes Matara forget the key. It stays valid at Scenario until you delete it there.

## Media models

An agent's list has, in this order:

1. The trained models of the key's project.
2. The project's workflows that are ready to run.
3. The public models Scenario features.

Any other public model of Scenario works too, by its id, such as `model_bfl-flux-2-dev`. Matara lists images, videos and audio, so models that make something else, such as 3D, are not in the list and work by their id.

An agent asks for a model's input, which is the one Scenario describes for it, and sends it as it is. A trained model takes the input of the model it runs on, such as FLUX.1 Dev for a `flux.1-lora`.

An input file is a Scenario asset id or a data URL. Every result is named after its asset id, so the agent can use it in a next step.

The Workbench's provider fetches each file from Scenario into the Workbench. The Extension waits up to 8 minutes for a result.
