// SPDX-License-Identifier: AGPL-3.0-or-later
// A search ends where the photos no longer fit what was typed (ADR 0084).
//
// The photo service orders all photos by how near they are and returns them
// all. alp-ml sends what was typed with a length of its own: a photo fits when
// the product is 1 or more, so when its distance is at most 1 - 1 / length.
// Numbers of a photo ("View similar photos") have the length 1 and are left
// alone. Anything unexpected: the photo service's own answer, and one line in
// the log.
//
// Loaded before the photo service (NODE_OPTIONS=--import), from its own folder
// so that `kysely` and the class are the ones it uses itself.
const say = (what) => console.error(`alp-search-cut: ${what}`);
try {
  await import("reflect-metadata");
  const { sql } = await import("kysely");
  const { SearchRepository } = await import("./repositories/search.repository.js");
  for (const name of ["searchSmart", "searchSmartV3"]) {
    const own = SearchRepository.prototype[name];
    if (typeof own !== "function") {
      say(`no ${name}`);
      continue;
    }
    SearchRepository.prototype[name] = async function (pagination, options, ...more) {
      const r = await own.call(this, pagination, options, ...more);
      try {
        const long = Math.hypot(...JSON.parse(options.embedding));
        if (!r?.items?.length || !(long > 1.01)) return r;
        const fit = await this.db
          .selectFrom("smart_search")
          .select("assetId")
          .where("assetId", "in", r.items.map((i) => i.id))
          .where(sql`embedding <=> ${options.embedding}`, "<=", 1 - 1 / long)
          .execute();
        if (fit.length === r.items.length) return r;
        const ids = new Set(fit.map((f) => f.assetId));
        const cut = { ...r, items: r.items.filter((i) => ids.has(i.id)) };
        // The rest is farther still.
        if ("hasNextPage" in cut) cut.hasNextPage = false;
        if ("nextCursor" in cut) cut.nextCursor = null;
        return cut;
      } catch (e) {
        say(e?.message);
        return r;
      }
    };
  }
} catch (e) {
  say(e?.message);
}
