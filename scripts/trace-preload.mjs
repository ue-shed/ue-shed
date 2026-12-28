// A .ts entry in NODE_OPTIONS makes tsx fall back to the deprecated module.register()
// loader. Let Node load the tracer so traced and untraced CLIs use the same loader.
import "./trace-process.ts";
