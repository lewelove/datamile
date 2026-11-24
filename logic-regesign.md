currently all `logic` (orders/filters/shelves/etc) are in a bad shape. we need to think how to radically redesign architecture to make fundamentals defined in config, and then drive them at inference time.

we strip the logic to bare bones primitives:

`filter` is a predicate and answers which media belongs to which filter name

`order` returns data for each media to sort them with, applied on top of a `filter`

`formatter` is a freeform function that reads collision result of a `filter` and `order`, returns arbitrary data from it

`shelf` is a stable collision of inline/referenced `filter` and `order`, defined in a config

we need to think how to express current `grouper` and `filter` using unified notation using this primitives

---

the idea is to let user define arbitrary primitives (either media scoped / generic) and then collide them freely in real time in client. then the `library` and `cabinet` become an inference time concepts, not something baked in config
