// Latest release (from CHANGELOG.md at build time) for the LP's price sticker:
// served at /crateforge/docs/release.json so the LP needs no build step.
export const GET = () =>
  new Response(JSON.stringify(__CF_RELEASE__), {
    headers: { "content-type": "application/json" },
  });
