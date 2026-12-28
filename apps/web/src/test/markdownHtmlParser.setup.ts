// Tests read the markdown pipeline synchronously, so its on-demand HTML parser loads first, as the app's idle warm-up
// does. A test of the missing parser calls setMarkdownHtmlParserLoader.
import { loadMarkdownHtmlParser } from "../lib/markdown/markdownHtmlParser.ts";

await loadMarkdownHtmlParser();
