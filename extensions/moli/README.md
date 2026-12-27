# Moli Extension

The Moli Extension reads web pages for agents with [Moli](https://github.com/lexmount/moli), a headless browser. It needs no account and no key.

It is a Matara Extension that speaks Extension protocol version 1. It asks for no Extension Hooks and stores nothing.

## Run and register it

Run `ghcr.io/arig-si/ducktory-community-extensions:latest` with the command `ducktory-moli` on a private network reachable from your Matara server. Matara connects to container port `8080`. It needs no published port and no volume. The container opens the pages, so it needs to reach the internet.

Register it as the [GitHub Extension](../github/README.md#run-and-register-it) is, with the identifier `ai.ducktory.moli` and its own address, such as `ws://extension-moli:8080/matara`.

Set `MATARA_EXTENSION_KEY` to the registration response's `data.key`.

## Read pages

Agents find the web provider `moli`, which reads single pages and does not search. For each page the Extension runs the browser once: it loads the page, runs its scripts and waits until the network is quiet. The agent gets the page's title and its main content as markdown, without menus and footers. A page too small to have a main part is given whole.

A text of up to 4,000 bytes is the answer itself, short enough for an agent's harness to show it whole. A longer one goes into a file in the Workbench, `web/<host>-<number>.md`, through a command there, which needs `sh` and `base64`; the agent gets its path. Reading the same address again replaces the file.

A page that cannot be read gives the agent the browser's reason, such as its HTTP status.

## Limits

- Only `http` and `https` addresses are read.
- The browser refuses private and local addresses, for the page and for everything the page loads, and it cannot open files of the container.
- A response larger than 10 MB is refused.
- A page has 30 seconds to become ready, and is read as it is by then. A browser that has not ended after 60 seconds is stopped.
- The browser gets none of the container's environment, so it uses no proxy and does not hold the Extension's key.
- Four browsers run at once, each taking about 100 MB. Further pages wait.
- A file that is not a web page, such as a PDF, is not read.

## Moli in the image

The image holds Moli 1.1.37 in `/opt/moli`, with its licences (Apache-2.0 or MIT). The image's build downloads it from Moli's release on GitHub and checks its SHA-256. To take a new version, change the two addresses and checksums in the [Dockerfile](../../Dockerfile).
