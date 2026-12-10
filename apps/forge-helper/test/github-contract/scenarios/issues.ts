import type { Scenario } from '../scenario.ts';
const key = { cwd: '/synthetic', host: 'github.com', repository: 'acme/web', number: 7 };
const issue = { number: 7, html_url: 'https://github.com/acme/web/issues/7', title: 'A bug', state: 'open', state_reason: null, body: 'description', comments: 1, user: {login:'octocat', name:null, avatar_url:null}, labels: [{name:'bug', color:'ff0000'}], assignees: [], updated_at:'2026-12-10T00:00:00Z' };
const permission = { viewer: {id:'USER_42'}, repository: {viewerPermission:'WRITE', viewerCanCreateIssues:true, issue: {viewerCanUpdate:true, viewerCanUpdateMetadata:true, viewerCanClose:true, viewerCanReopen:true}} };
const candidates = { repository: {labels:{nodes:[{name:'bug'}],pageInfo:{hasNextPage:false}},assignableUsers:{nodes:[{login:'octocat'}],pageInfo:{hasNextPage:true}}} };
const comment = {id:42, html_url:'https://github.com/acme/web/issues/7#issuecomment-42', body:'hello', created_at:'2026-12-10T00:00:00Z', user:null};
const cases: Array<{name:string;method:string;params:Record<string,unknown>;body:unknown}> = [
 {name:'get',method:'issue.get',params:key,body:issue},
 {name:'comments',method:'issue.comments',params:{...key,page:1},body:[comment]},
 {name:'search',method:'issue.search',params:{...key,page:1,state:'open',query:'bug',labels:[],assignedToMe:false},body:{total_count:1,incomplete_results:false,items:[issue]}},
 {name:'capabilities',method:'issue.capabilities',params:key,body:{data:permission}},
 {name:'candidates',method:'issue.candidates',params:key,body:{data:candidates}},
];
export const scenarios: Scenario[] = cases.flatMap(({name,method,params,body}) => [
 {file:`issues/${name}-ok.json`,name:`${method}: valid result`,method,params,answer:()=>({body})},
 ...[401,403,404].map(status=>({file:`issues/${name}-${status}.json`,name:`${method}: ${status}`,method,params,answer:()=>({status,body:{message:'error'}})})),
 {file:`issues/${name}-rate.json`,name:`${method}: primary limit`,method,params,answer:()=>({status:403,body:{message:'API rate limit exceeded'},headers:{'x-ratelimit-remaining':'0','x-ratelimit-reset':'1796950800'}})},
 {file:`issues/${name}-malformed.json`,name:`${method}: malformed answer`,method,params,answer:()=>({body:{}})},
]);
scenarios.push(
 {file:'issues/get-enterprise.json',name:'issue.get: enterprise server',method:'issue.get',params:{...key,host:'ghe.example.com'},answer:()=>({status:404,body:{message:'Not Found'}})},
 {file:'issues/get-enterprise-ok.json',name:'issue.get: enterprise server issue keeps its web URL',method:'issue.get',params:{...key,host:'ghe.example.com'},answer:(req)=>req.path==='/api/v3/repos/acme/web/issues/7'?({body:{...issue,html_url:'https://ghe.example.com/acme/web/issues/7'}}):({status:599})},
 {file:'issues/comments-enterprise-last.json',name:'issue.comments: enterprise Link header on the API origin',method:'issue.comments',params:{...key,host:'ghe.example.com',page:0},answer:(req)=>req.index===0?({body:[{...comment,html_url:'https://ghe.example.com/acme/web/issues/7#issuecomment-42'}],headers:{link:'<https://ghe.example.com/api/v3/repos/acme/web/issues/7/comments?per_page=20&page=2>; rel="last"'}}):({body:[{...comment,html_url:'https://ghe.example.com/acme/web/issues/7#issuecomment-42'}]})},
 {file:'issues/get-pull-request.json',name:'issue.get: a pull request is not an issue',method:'issue.get',params:key,answer:()=>({body:{...issue,pull_request:{}}})},
 {file:'issues/capabilities-enterprise.json',name:'issue.capabilities: enterprise GraphQL',method:'issue.capabilities',params:{...key,host:'ghe.example.com'},answer:()=>({body:{data:permission}})},
 {file:'issues/candidates-enterprise.json',name:'issue.candidates: enterprise GraphQL',method:'issue.candidates',params:{...key,host:'ghe.example.com'},answer:()=>({body:{data:candidates}})},
 {file:'issues/comments-last.json',name:'issue.comments: resolve last page',method:'issue.comments',params:{...key,page:0},answer:(req)=>req.index===0?({body:[comment],headers:{link:'<https://api.github.com/repos/acme/web/issues/7/comments?per_page=20&page=3>; rel="last"'}}):({body:[comment]})}
);
for (const [method, extra, response] of [
 ['issue.create',{title:'New issue',body:'text'},{number:8,html_url:'https://github.com/acme/web/issues/8'}],
 ['issue.comment',{body:'hello'},{id:42}],
 ['issue.update',{title:'Updated'},{number:7,title:'Updated'}],
 ['issue.state',{state:'closed'},{number:7,state:'closed'}],
] as const) {
 const label=method.slice(6);
 scenarios.push({file:`issues/${label}-write-ok.json`,name:`${method}: permission, verification and mutation`,method,params:{...key,...extra},answer:(req)=>req.index===0?{body:{data:permission}}:req.method==='GET'?{body:{number:7}}:{status:label==='create'||label==='comment'?201:200,body:response}});
 scenarios.push({file:`issues/${label}-write-denied.json`,name:`${method}: permission refused`,method,params:{...key,...extra},answer:()=>({body:{data:{...permission,repository:{...permission.repository,viewerPermission:'READ',viewerCanCreateIssues:false,issue:{viewerCanUpdate:false,viewerCanUpdateMetadata:false,viewerCanClose:false,viewerCanReopen:false}}}}})});
 scenarios.push({file:`issues/${label}-write-unknown.json`,name:`${method}: unusable mutation reply`,method,params:{...key,...extra},answer:(req)=>req.index===0?{body:{data:permission}}:req.method==='GET'?{body:{number:7}}:{status:label==='create'||label==='comment'?201:200,body:{}}});
}
scenarios.push(
 {file:'issues/search-created.json',name:'issue.search: account fenced created-since search',method:'issue.search',params:{...key,page:1,state:'open',query:'',labels:[],assignedToMe:false,createdSince:'2026-12-01T00:00:00Z',expectedAccountId:'USER_42'},answer:(r)=>r.index===0?{body:{data:permission}}:{body:{total_count:1,incomplete_results:false,items:[issue]}}},
 {file:'issues/search-account-mismatch.json',name:'issue.search: account mismatch',method:'issue.search',params:{...key,page:1,state:'open',query:'',labels:[],assignedToMe:false,createdSince:'2026-12-01T00:00:00Z',expectedAccountId:'OTHER'},answer:()=>({body:{data:permission}})},
 {file:'issues/search-enterprise.json',name:'issue.search: enterprise server',method:'issue.search',params:{...key,host:'ghe.example.com',page:1,state:'open',query:'',labels:[],assignedToMe:false},answer:()=>({body:{total_count:0,incomplete_results:false,items:[]}})},
 {file:'issues/comments-enterprise.json',name:'issue.comments: enterprise server',method:'issue.comments',params:{...key,host:'ghe.example.com',page:1},answer:()=>({body:[]})}
);
for (const [method, extra] of [['issue.create',{title:'New issue',body:'text'}],['issue.comment',{body:'hello'}],['issue.update',{title:'Updated'}],['issue.state',{state:'closed'}]] as const) {
 const label=method.slice(6);
 for (const status of [401,403,404]) scenarios.push({file:`issues/${label}-write-${status}.json`,name:`${method}: ${status} in precondition`,method,params:{...key,...extra},answer:()=>({status,body:{message:'error'}})});
 scenarios.push({file:`issues/${label}-write-rate.json`,name:`${method}: rate limited precondition`,method,params:{...key,...extra},answer:()=>({status:403,body:{message:'API rate limit exceeded'},headers:{'x-ratelimit-remaining':'0','x-ratelimit-reset':'1796950800'}})});
 scenarios.push({file:`issues/${label}-write-enterprise.json`,name:`${method}: enterprise denied`,method,params:{...key,host:'ghe.example.com',...extra},answer:()=>({status:403,body:{message:'forbidden'}})});
}
