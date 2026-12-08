// Puts the current page's Camelot key on :root, so the whole frame (links,
// sidebar mark, waveform, hot cues) takes that key's colour.
import { defineRouteMiddleware } from "@astrojs/starlight/route-data";
import { currentLink, rootKeyCss } from "./lib/camelot";

export const onRequest = defineRouteMiddleware((context) => {
  const route = context.locals.starlightRoute;
  const cur = currentLink(route.sidebar as any);
  if (!cur) return;
  route.head.push({ tag: "style", attrs: {}, content: rootKeyCss(cur.key) });
});
