# ADR 0084: A search has an end

Status: accepted (2026-12-25, a real computer's report: "car" found the cars, every other search showed more or less the
same photos). Adds to ADR 0056.

## What it was

The model, the numbers and their order are right: with the real photo service and both models, "car", "dog", "beach",
"night" and "a receipt" have the right photos first (T-GALLERY-01). But the photo service (v3.3.3, `searchSmart`) orders all
photos by how near they are and returns them all. A search for something that is in no photo showed every photo. And a few
photos are a little near to everything, so they came first each time. An index that is half done makes it look worse: only
the photos looked at so far can be found.

## Decision

1. `alp-ml` takes away from every search what ordinary searches have in common (the average of 12, `search.rs`), and puts
   short searches in a caption ("a photo of a dog").
2. The length of the numbers it answers says how near is near enough (`Spec::fits`). Nothing else has to know the model.
3. `alp-search-cut.mjs` leaves out what does not fit. It is loaded into the photo service with `NODE_OPTIONS=--import` and
   wraps its search; no file of the photo service is changed. When it does not fit a later version, it says so in the log
   and the search works as before. T-GALLERY-01 fails then.
4. "View similar photos" is not cut.

Measured on 160 public photos of 16 topics (`tools/ml/search-cut.py`), the first ten of each search that are right:
small model 74 % before, 79 % now; medium 82 % before, 86 % now. With the cut, about 7 of 10 photos shown are of the topic
and 8 of 10 photos of the topic are shown (many of the "wrong" ones are right too: there are people at a wedding).

In a language that is written from right to left the models know less: the first ten are right in 46 % (small) and 53 %
(medium). The small model leaves out two of three photos of the topic, the medium one shows three wrong photos for each right
one. Concrete things (dog, cat, car, boat) work, others hardly.

Other ways: a cut without step 1 shows more wrong photos for the same number of right ones; a changed copy of the photo
service's file would have to be made again for every version.

## Consequences

- A search for something that is not there says that nothing was found.
- Some photos that fit only a little are no longer shown. `fits` is the one number to change.
- Letters without a meaning still find some photos.
