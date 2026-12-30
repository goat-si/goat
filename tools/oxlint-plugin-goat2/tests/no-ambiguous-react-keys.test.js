// @ts-check
// discipline-allow: test-bloat-ratio The rule these cases cover is in src/rules, which the per-folder ratio does not pair.
import rule from "../src/rules/no-ambiguous-react-keys.js";
import { ruleTester } from "./helpers.js";

const filename = "apps/web/src/threads/ThreadColumn.tsx";
const valid = (/** @type {string} */ name, /** @type {string} */ code) => ({ name, filename, code });
const invalid = (/** @type {string} */ name, /** @type {string} */ code, /** @type {Array<[string, Record<string, string>]>} */ ...errors) =>
  ({ name, filename, code, errors: errors.map(([messageId, data]) => ({ messageId, data })) });
/** The shape of #7974: a queue element kept in a const joins a status element that another module built. */
const slots = (/** @type {string} */ key) =>
  "function Column({ card, persistence }) { const queued = card ? <Queued key={" + key + "} /> : null; const slot = card ? null : <Slot />; return <>{slot}{persistence.status}{queued}</>; }";
const helper = (/** @type {string} */ key) =>
  "export function persistenceComposerBanner(props) { return (<Banner.Attachment key={" + key + "}><Banner.Root /></Banner.Attachment>); }";
const people = (/** @type {string} */ one, /** @type {string} */ two) =>
  "const Detail = ({ d, scope }) => <div>{d.reviewers ? <Reviewers /> : null}{d.assignees !== undefined ? <PrAssignees key={" + one + "} /> : null}{d.milestone && <PrMilestone key={" + two + "} />}</div>;";
const crumbs = (/** @type {string} */ key) => "const Crumbs = ({ crumbs }) => <ol>{crumbs.map((crumb) => { const last = !crumb.next; return <li key={" + key + "}>{last}</li>; })}</ol>;";

ruleTester().run("no-ambiguous-react-keys", rule, {
  valid: [
    valid("#7974 fixed at the slot", slots("`queued-${card.id}`")),
    valid("#7974 fixed in the helper", helper("`persistence-${props.threadId}`")),
    valid("a prefixed key held in a const, in a slot and in a helper", slots("key").replace("{ const", "{ const key = \"queued-\" + card.id; const") + helper("key").replace("{ return", "{ const key = `p-${props.id}`; return")),
    valid("PR people with their own prefixes", people("`assignees:${scope}`", "`milestone:${scope}`")),
    valid("breadcrumbs keyed by kind and path", crumbs("`${crumb.kind}:${crumb.path}`")),
    valid("branches of one slot never render together", "const A = ({ id, on }) => <div>{on ? <B key={id} /> : <C key={id} />}</div>;"),
    valid("two lists are two separate arrays", "const A = ({ a, b }) => <ul>{a.map((x) => <li key={x.id} />)}{b.map((x) => <li key={x.id} />)}</ul>;"),
    valid("a remount key beside text and unkeyed elements", "const A = ({ id, title }) => <div>{title}<Editor key={id} /><Footer /></div>;"),
    valid("a counter gives each sibling a new key", "const A = ({ next }) => <div><B key={next()} /><C key={next()} /></div>;"),
    valid("a private row renderer", "const A = ({ rows }) => { const row = (r) => <Row key={r.id} />; return <ul>{rows.map(row)}</ul>; };"),
    valid("a component keys its own root", "export function Panel({ id }) { return <Body key={id} />; }"),
    valid("a null marker for a typed id", "const A = ({ ids }) => <ul>{ids.map((id) => <li key={id ?? \"all\"} />)}</ul>;"),
    valid("a fallback outside a list has no siblings to meet", "const A = ({ id }) => <Editor key={id || \"new\"} />;"),
    { ...valid("tests are skipped", people("scope", "scope")), filename: "apps/web/src/forge/Detail.test.tsx" },
  ],
  invalid: [
    invalid("#7974: a bare id beside a slot from elsewhere", slots("card.id"), ["slotKey", { key: "card.id" }]),
    invalid("#7974: an exported helper hides a bare id", helper("props.threadId"), ["helperKey", { name: "persistenceComposerBanner", key: "props.threadId" }]),
    invalid("an exported arrow helper, with a wrapped id", "export const banner = (p) => p.on && <Banner key={`${p.id}`} />;", ["helperKey", { name: "banner", key: "`${p.id}`" }]),
    invalid("an exported hook, with the id held in a const", "export const useBanner = (p) => { const id = p.id; return <Banner key={id} />; };", ["helperKey", { name: "useBanner", key: "id" }]),
    invalid("V1PullRequestDetailSurface: assignees and milestone share a scope", people("scope", "scope"), ["siblingKey", { key: "scope" }]),
    invalid("the same literal key twice, one through a const", "function A({ on }) { const b = <B key=\"x\" />; return <div>{b}{on && <C key={\"x\"} />}</div>; }", ["siblingKey", { key: "\"x\"" }]),
    invalid("FileBreadcrumbs: a folder can be named like the fallback", crumbs("crumb.path || \"project\""), ["literalFallback", { text: "project" }]),
  ],
});
