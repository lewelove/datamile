make datamile-media a reference implementation of media types supported by interfaces (album, film, lp, cd, cassette, game, etc), and write complete reference standard documentation

adopt Semver

make review-docs-correctness and review-docs-formatting agents

add "Moved: X" update report string. heuristic: lock was changed ONLY in {media_type}.location.path

drop zeros from report string

remove the path string from an update message

readme note:
I don't believe in intellectual property. Fuck copyright and IP laws. But until they are abolished — the project is AGPL-3.0 licensed and intended to stay that way.

add interfaces/albums/ to scope interfaces for album collection

add datamile typescript library to make writing interfaces very easy, keep all plumbing there, reuse across interfaces

add interfaces/albums/web-app-mobile/; move web-app/ to web-app-desktop/

add interfaces/albums/topsters/ to build custom grids of albums in the collection

add documentation of standard media types, their tags, and thier tree structure. useful as reference for building future interfaces

add config key names standardisation to only lowercase and _ everywhere, reject at config eval time, canonicalize action calls (from x CLI only) - to _; keep rest of api WYSIWYG

add datamile-client that types all data and api calls and makes them easy to use in any datamile client written in rust. make the same library just in typescript

add validity check of json and toml strings in stdlib

add ws/ endpoint that streams server logs so they can be inspected from all interfaces

add mandatory "which test to drop" to the spec review before implementation

add a shell autocomplete generation and update to the running server. this way users can append `import ~/.local/share/datamile/autocomplete/*.sh` into their shell configs and get ID autocomplete on `datamile x <name> --target ID`. think of other uses

add server address to instance.lock. structure instance as json. this way any client running on the same machine as server can instantly know where it is by default

add pure functional expression wrapper in Lua that will make sure the wrapped fn is pure and thus cacheable via bytecode hashing
