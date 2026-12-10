import type { Scenario, Reply } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const users = { data: { repository: { assignableUsers: { pageInfo: { hasNextPage: true }, nodes: [ { login: "author", name: "Author", avatarUrl: "https://avatars.example/author" }, { login: "alice", name: "Alice", avatarUrl: "https://avatars.example/alice" } ] }, pullRequest: { author: { __typename: "User", login: "author" }, reviewRequests: { nodes: [{ requestedReviewer: { __typename: "Team", slug: "team", combinedSlug: "acme/team", teamName: "Team", teamAvatarUrl: null } }] } } } } };
const labels = { data: { repository: { labels: { pageInfo: { hasNextPage: true }, nodes: [{ name: "bug", color: "ff0000", description: null }] }, pullRequest: { labels: { nodes: [{ name: "old" }, { name: "bug" }] } } } } };
const methods = [
  { id: "reviewers", method: "pr.reviewer_candidates", params: {}, body: users },
  { id: "labels", method: "pr.label_candidates", params: {}, body: labels },
  { id: "bases", method: "pr.base_candidates", params: {}, body: [{ name: "main" }, { name: "dev" }] },
  { id: "request", method: "pr.request_reviewers", params: { reviewers: [{id:"alice",kind:"user"},{id:"team",kind:"team"}], requested: true }, body: {} },
  { id: "set-labels", method: "pr.set_labels", params: { labels: ["bug"], applied: true }, body: [] },
] as const;
export const scenarios: Scenario[] = [];
for (const item of methods) {
  const add = (suffix: string, params: Record<string, unknown>, answer: () => Reply) => scenarios.push({ file: `metadata/${item.id}-${suffix}.json`, name: `${item.method} ${suffix}`, method: item.method, params: { ...key, ...item.params, ...params }, answer });
  add("success", {}, () => ({ body: item.body }));
  add("enterprise", {host:"ghe.example.com"}, () => ({ body: item.body }));
  add("unauthorized", {}, () => ({ status:401, body:{message:"Bad credentials"} }));
  add("forbidden", {}, () => ({ status:403, body:{message:"Resource not accessible by integration"} }));
  add("not-found", {}, () => ({ status:404, body:{message:"Not Found"} }));
  add("rate-limit", {}, () => ({ status:403, headers:{"x-ratelimit-resource":item.id === "reviewers" || item.id === "labels" ? "graphql" : "core", "x-ratelimit-limit":"5000", "x-ratelimit-remaining":"0", "x-ratelimit-reset":"1796950800"}, body:{message:"API rate limit exceeded"} }));
  add("malformed", {}, () => ({ body:"not-json" }));
}
scenarios.push(
 { file:"metadata/reviewers-invalid-shape.json", name:"reviewers invalid schema", method:"pr.reviewer_candidates", params:key, answer:()=>({body:{data:{repository:{assignableUsers:{pageInfo:{hasNextPage:false},nodes:[{login:42}]},pullRequest:null}}}}) },
 { file:"metadata/labels-invalid-shape.json", name:"labels invalid schema", method:"pr.label_candidates", params:key, answer:()=>({body:{data:{repository:{labels:{pageInfo:{hasNextPage:false},nodes:[{name:42}]},pullRequest:null}}}}) },
 { file:"metadata/reviewers-invalid-nested.json", name:"reviewers malformed requested reviewer", method:"pr.reviewer_candidates", params:key, answer:()=>({body:{data:{repository:{...users.data.repository,pullRequest:{author:null,reviewRequests:{nodes:[{requestedReviewer:{__typename:"Team",slug:"team"}}]}}}}}}) },
 { file:"metadata/labels-missing-pr.json", name:"labels missing pull request field", method:"pr.label_candidates", params:key, answer:()=>({body:{data:{repository:{labels:labels.data.repository.labels}}}}) },
 { file:"metadata/request-lost-answer.json", name:"reviewer request outcome unknown", method:"pr.request_reviewers", params:{...key,reviewers:[{id:"alice",kind:"user"}],requested:true}, answer:()=>"close" },
 { file:"metadata/labels-lost-answer.json", name:"label mutation outcome unknown", method:"pr.set_labels", params:{...key,labels:["bug"],applied:true}, answer:()=>"close" },
 { file:"metadata/bases-over-limit.json", name:"more than 100 branches refused", method:"pr.base_candidates", params:key, answer:()=>({body:Array.from({length:101},(_,i)=>({name:`branch-${i}`}))}) },
 { file:"metadata/bases-invalid-name.json", name:"invalid branch name refused", method:"pr.base_candidates", params:key, answer:()=>({body:[{name:"bad branch"}]}) },
 { file:"metadata/request-extra-field.json", name:"unknown write field refused", method:"pr.request_reviewers", params:{...key,reviewers:[{id:"alice",kind:"user"}],requested:true,unexpected:1}, answer:()=>({status:599}) },
 { file:"metadata/request-remove.json", name:"remove reviewer requests", method:"pr.request_reviewers", params:{...key,reviewers:[{id:"team",kind:"team"}],requested:false}, answer:()=>({body:{}}) },
 { file:"metadata/remove-labels.json", name:"remove labels serially", method:"pr.set_labels", params:{...key,labels:["bug","need review"],applied:false}, answer:()=>({body:[]}) },
 { file:"metadata/request-invalid.json", name:"invalid reviewer request is refused", method:"pr.request_reviewers", params:{...key,reviewers:[],requested:true}, answer:()=>({status:599}) },
 { file:"metadata/labels-invalid.json", name:"invalid label request is refused", method:"pr.set_labels", params:{...key,labels:[],applied:true}, answer:()=>({status:599}) },
 { file:"metadata/reviewer-query.json", name:"reviewer search", method:"pr.reviewer_candidates", params:{...key,query:"ali"}, answer:()=>({body:users}) },
 { file:"metadata/bases-limit.json", name:"100 branches are truncated", method:"pr.base_candidates", params:key, answer:()=>({body:Array.from({length:100},(_,i)=>({name:`branch-${i}`}))}) },
);
