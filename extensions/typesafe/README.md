# TypeSafe AI Extension

The TypeSafe AI Extension holds the API key of one [TypeSafe AI](https://typesafe.ai) account, and lets agents ask TypeSafe's decision model, Jev.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks. Matara stores its state.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-typesafe` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.typesafe` and its own address, such as `ws://extension-typesafe:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

## Add an API key

As an Owner, open **Settings** in Matara and choose **Add API key** on the TypeSafe AI card. Paste a key from [TypeSafe's console](https://console.typesafe.ai/keys). The Extension asks TypeSafe for its list of models to see whether it accepts the key, which uses no tokens, and Matara stores the key as a secret. No page shows it again.

**Remove key** makes Matara forget the key. It stays valid at TypeSafe until you delete it there.

## Decisions

While TypeSafe accepts the key, agents find the decision provider `jev`. It answers yes or no questions, choices of up to 255 options and scores of up to 10 levels. A score is the level nearest to Jev's weighted mean.

Questions may be about pictures in the Workbench: PNG or JPEG, 280 to 1568 pixels a side, at most 16 MiB each and about 24 MiB together. Jev takes no video. Reading the pictures needs `sh` and `base64` in the Workbench. TypeSafe says its [image support](https://docs.typesafe.ai/images.md) is not yet ready for production.
