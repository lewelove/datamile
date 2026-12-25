import { plugin } from "bun";
import { compile, compileModule } from "svelte/compiler";

const transpiler = new Bun.Transpiler({ loader: "ts" });
const target = process.env.SVELTE_TEST_TARGET === "client" ? "client" : "server";

// Compile Svelte modules and components so bun tests run the real code.
plugin({
  name: "svelte-test",
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async (args) => {
      const source = await Bun.file(args.path).text();
      const js = transpiler.transformSync(source);
      const out = compileModule(js, { filename: args.path, generate: target });
      return { contents: out.js.code, loader: "js" };
    });
    build.onLoad({ filter: /\.svelte$/ }, async (args) => {
      const source = await Bun.file(args.path).text();
      const out = compile(source, { filename: args.path, generate: target });
      return { contents: out.js.code, loader: "js" };
    });
  }
});
