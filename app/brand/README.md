# CCResDoc brand

The mark is a rounded document card with a header rule and five body lines.
The SVG favicon uses `#111111`, or `#ffffff` under `prefers-color-scheme: dark`.

This identity belongs to the CCResDoc documentation surface served from `app/`.
The native macOS app icon bundle under `src-tauri/icons/` is a separate asset
and is not regenerated from these files.

## Social card

[`source/social-card.svg`](source/social-card.svg) owns the approved 05-source-nodes
composition. It is a self-contained 1200 × 630 path-only SVG: charcoal `#191b1d`
background, the white document mark, the outlined `CCResDoc` wordmark, and the
source-node ornaments clipped at the outer edges. The same opaque PNG is served
at `public/img/social-card.png`.

Normal app builds use the committed PNG and need none of the rendering tools.
To regenerate it, install the optional tools into a temporary directory and run
the renderer from `app/`:

```sh
social_tools="$(mktemp -d)"
npm install --prefix "$social_tools" --no-save --package-lock=false \
  @resvg/resvg-js@2.6.2 sharp@0.35.6
NODE_PATH="$social_tools/node_modules" node brand/source/render-social-card.cjs
```

The renderer reads the SVG, rasterizes it at 3600 px wide with resvg, then uses
sharp to remove the alpha channel, resize to 1200 px wide and encode the opaque
PNG at compression level 9. Rendering writes only `public/img/social-card.png`.
