//! A person's approval of a control plan (human_approval/1), from the card to the receipt.
//!
//! [Approvals] is one per data folder. For a plan above R0 it signs an offer, opens the card in the asking thread and
//! waits in a task of its own, so the click applies the plan also when the agent's call is gone. The click is an
//! accepted request in the thread's log. Only a person can answer one: the machine's own app, or a phone its owner
//! trusts ([goat2_contracts::is_control_approval]). Then the in-app key signs the answer, and
//! [HumanApprovalGate] checks binding, expiry and single use before anything is sent.
//!
//! The run fence is held only while this checks that the asking run is live. No step and no remote call waits under it.

use crate::mcp::refusal;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use goat2_contracts::human_approval::{
    ActionApproval, ActionOffer, ApprovalDisplayField, ApprovalRequester, ApprovalRiskClass,
    HumanApprovalDecision, LeaseKey, LeaseTerms, MAX_DISPLAY_VALUE_CHARS, MAX_LEASE_GRANTS,
    RequestOrigin as AskedBy, UvMethod, approval_key_id, canonical_args_hash, check_text,
};
use goat2_contracts::{
    ActionRisk, ActionStep, ControlAction, ControlFrame, ControlPlanReview, ControlRiskClass,
    RequestOutcome,
};
use goat2_host_kit::push::sign::{PushSigner, SeedSigner};
use goat2_host_mcp::human_approval_lease::{
    ExecutionOutcome, HumanApprovalGate, LeaseGrantRequest, LeaseRequest, MAX_LEASE_TTL_MS,
    StartedExecution, human_approval_error_to_surface,
};
use goat2_host_ports::human_approval::{
    ActionDescription, ActionRequest, ApprovalPolicy, ApproverKey, ApproverKeys,
    HumanApprovalError, LOCAL_APP_DEVICE, SystemApprovalClock,
};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::card;
use super::execute::{Finished, new_receipt, run_steps};
use super::receipts;
use super::request::{self, Answer, Standing};
use super::resolve::{Resolved, approval_class, this_machine};
use super::review::{Look, review};
use super::{RUN, Refused, receipts_unavailable};
use crate::api::{ActiveCodeCellCall, Caller, ErrorCode, Handoff, SurfaceError, SurfaceResult};
use crate::core::Host;

/// How often one lease allows the same change.
const LEASE_USES: u8 = 10;

/// What this machine says about the calls it asks about, by the hash of their arguments. The entries come from the
/// resolved plan and a fresh read of the state, right before the gate asks.
#[derive(Default)]
struct Described(Mutex<HashMap<[u8; 32], ActionDescription>>);

impl ApprovalPolicy for Described {
    fn describe(&self, action: &str, args: &Value) -> Option<ActionDescription> {
        let key = canonical_args_hash(action, args).ok()?;
        lock(&self.0).get(&key).cloned()
    }
}

/// Signs for the person who clicked in GOAT. Made new at each start and kept in memory. It answers only what
/// [Approvals] saw a person accept.
struct InAppKey {
    signer: SeedSigner,
    entry: ApproverKey,
}

impl InAppKey {
    fn new() -> Self {
        let signer = SeedSigner::new(&rand::random());
        let entry = ApproverKey {
            public_key: signer.public_key(),
            uv_method: Some(UvMethod::InAppConfirmation),
            device_id: LOCAL_APP_DEVICE.to_owned(),
            enrollment: 0,
        };
        Self { signer, entry }
    }

    fn answer(&self, offer: &ActionOffer, decision: HumanApprovalDecision) -> ActionApproval {
        let mut approval = ActionApproval {
            offer_hash: offer.offer_hash(),
            decision,
            approver_key_id: approval_key_id(&self.entry.public_key),
            uv_method: UvMethod::InAppConfirmation,
            signature: Vec::new(),
        };
        approval.signature = self.signer.sign(&approval.signing_bytes()).to_vec();
        approval
    }
}

impl ApproverKeys for InAppKey {
    fn approver_key(&self, key_id: &str) -> Option<ApproverKey> {
        (approval_key_id(&self.entry.public_key) == key_id).then(|| self.entry.clone())
    }
}

/// A person's value before a change and the one the change left. Agents never see either.
#[derive(Clone)]
pub(super) struct Kept {
    pub before: Value,
    pub left: Value,
}

#[derive(Clone)]
enum Progress {
    Preparing,
    /// The card is open.
    Waiting(Box<Handoff>),
    /// The person approved, and the plan is being sent.
    Running,
    /// The receipt is saved, or nothing ran.
    Done(Result<(), SurfaceError>),
}

struct Flight {
    plan_hash: String,
    asked_hash: String,
    progress: watch::Receiver<Progress>,
}

pub(super) struct Approvals {
    pub gate: HumanApprovalGate,
    person: Arc<InAppKey>,
    described: Arc<Described>,
    /// Plans that are being asked about or sent, by run id. A repeated call joins the one that is there.
    flights: Mutex<HashMap<String, Flight>>,
    /// Runs whose steps are being sent. Until they end, their receipts say that the outcome is unknown.
    running: Mutex<HashSet<String>>,
    kept: Mutex<BTreeMap<(String, String), Kept>>,
    /// What the actions of a run answered, by step, until control.run returns it. An invite is shown this once and is
    /// never written down.
    answers: Mutex<BTreeMap<String, Vec<(String, Value)>>>,
    /// One Undo at a time.
    pub undo: tokio::sync::Mutex<()>,
}

/// The approvals of this host's data folder.
pub(super) fn service(host: &Host) -> Arc<Approvals> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Approvals>>>> = OnceLock::new();
    let dir = host.options().data_dir.clone();
    let mut all = lock(ALL.get_or_init(Mutex::default));
    let approvals = all.entry(dir.clone()).or_insert_with(|| {
        let (person, described) = (Arc::new(InAppKey::new()), Arc::<Described>::default());
        let gate = HumanApprovalGate::new(
            &dir,
            Arc::new(SeedSigner::new(&rand::random())),
            person.clone(),
            described.clone(),
            Arc::new(SystemApprovalClock::new()),
        );
        Arc::new(Approvals {
            gate,
            person,
            described,
            flights: Mutex::default(),
            running: Mutex::default(),
            kept: Mutex::default(),
            answers: Mutex::default(),
            undo: tokio::sync::Mutex::default(),
        })
    });
    approvals.clone()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(error: HumanApprovalError) -> Refused {
    Box::new(human_approval_error_to_surface(error))
}

/// The gate writes its audit log to disk, so its calls run on a blocking thread.
async fn blocking<T: Send + 'static>(
    approvals: &Arc<Approvals>,
    call: impl FnOnce(&Approvals) -> Result<T, HumanApprovalError> + Send + 'static,
) -> Result<T, Refused> {
    let approvals = approvals.clone();
    tokio::task::spawn_blocking(move || call(&approvals))
        .await
        .map_err(|_| request::unavailable())?
        .map_err(refused)
}

/// What the arguments of one call are described as while it is decided. They are forgotten with it.
struct Descriptions<'a> {
    described: &'a Described,
    keys: Vec<[u8; 32]>,
}

impl<'a> Descriptions<'a> {
    fn new(approvals: &'a Approvals) -> Self {
        Self {
            described: &approvals.described,
            keys: Vec::new(),
        }
    }

    fn set(&mut self, action: &str, args: &Value, what: ActionDescription) -> Result<(), Refused> {
        let key = canonical_args_hash(action, args).map_err(|error| refused(error.into()))?;
        lock(&self.described.0).insert(key, what);
        self.keys.push(key);
        Ok(())
    }
}

impl Drop for Descriptions<'_> {
    fn drop(&mut self) {
        let mut described = lock(&self.described.0);
        for key in &self.keys {
            described.remove(key);
        }
    }
}

/// One step as a lease names it.
struct Grant {
    action: &'static str,
    subject: String,
    risk: ApprovalRiskClass,
}

/// What a lease would allow for this step. None when each such change needs a click of its own: it is destructive, it
/// widens what agents or others can reach, or DECISIONS.md asks for an approval each time. A personal setting (R1) is
/// allowed with any value. A sensitive one (R2) is allowed only as exactly the change the person saw.
fn grant(resolved: &Resolved, step: &ActionStep, class: &ActionRisk) -> Option<Grant> {
    let id = class.control.id;
    let leasable = matches!(
        class.risk,
        ControlRiskClass::R1Person | ControlRiskClass::R2Sensitive
    );
    if !leasable
        || class.expands_access
        || class.control.always_asks()
        || matches!(id, "remoteLiveAccess" | "computerUseEnabled")
    {
        return None;
    }
    let machine = match resolved.machine(step) {
        Some(machine) => format!("{} ({})", card::label(machine), machine.node_id),
        None => card::HERE.to_owned(),
    };
    let what = if class.risk == ControlRiskClass::R2Sensitive {
        format!("only {}", step.action.after())
    } else {
        match &step.action {
            ControlAction::SetDefaultAccount { driver, .. } => format!("any {driver} account"),
            ControlAction::InvokeControlFrame {
                frame: ControlFrame::SetMachineEnabled { node_id, .. },
            } => format!("on or off for {node_id}"),
            _ => "any value".to_owned(),
        }
    };
    let subject = card::visible(&format!("{machine}: {what}"));
    check_text("subject", &subject, MAX_DISPLAY_VALUE_CHARS - 32).ok()?;
    Some(Grant {
        action: id,
        subject,
        risk: approval_class(class.risk),
    })
}

/// The grants of every step above R0. None when one of them cannot be leased.
fn grants(resolved: &Resolved) -> Option<Vec<(usize, Grant)>> {
    let steps = resolved.plan.steps().iter().zip(&resolved.risks);
    let above = steps
        .enumerate()
        .filter(|(_, (_, class))| class.risk > ControlRiskClass::R0Routine);
    above
        .map(|(index, (step, class))| Some((index, grant(resolved, step, class)?)))
        .collect()
}

struct Lease {
    offer: ActionOffer,
    terms: LeaseTerms,
}

/// Marks a run as being sent for as long as it lives.
pub(super) struct Running {
    pub approvals: Arc<Approvals>,
    run_id: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        lock(&self.approvals.running).remove(&self.run_id);
    }
}

impl Approvals {
    /// None while another call sends this run.
    pub fn claim(self: &Arc<Self>, run_id: &str) -> Option<Running> {
        let is_first = lock(&self.running).insert(run_id.to_owned());
        is_first.then(|| Running {
            approvals: self.clone(),
            run_id: run_id.to_owned(),
        })
    }

    pub fn hold_answer(&self, run_id: &str, step: &str, answer: Value) {
        let mut all = lock(&self.answers);
        if all.len() >= 64 {
            all.pop_first();
        }
        (all.entry(run_id.to_owned()).or_default()).push((step.to_owned(), answer));
    }

    pub fn take_answers(&self, run_id: &str) -> Vec<(String, Value)> {
        lock(&self.answers).remove(run_id).unwrap_or_default()
    }

    /// Whether the steps of this run are being sent now, so its receipt is not the last word.
    pub fn is_running(&self, run_id: &str) -> bool {
        lock(&self.running).contains(run_id)
    }

    pub fn keep(&self, run_id: &str, step: &str, kept: Kept) {
        let mut all = lock(&self.kept);
        // As many as the receipts there can be, each with the most steps, is far more than anybody makes in one start.
        if all.len() >= 1024 {
            all.pop_first();
        }
        all.insert((run_id.to_owned(), step.to_owned()), kept);
    }

    pub fn kept(&self, run_id: &str, step: &str) -> Option<Kept> {
        lock(&self.kept)
            .get(&(run_id.to_owned(), step.to_owned()))
            .cloned()
    }

    /// Joins the flight of run_id, or starts it.
    fn flight(
        self: &Arc<Self>,
        host: &Host,
        caller: &Caller,
        resolved: &Resolved,
        asked_hash: String,
        run_id: &str,
        cell: Option<ActiveCodeCellCall>,
    ) -> Result<watch::Receiver<Progress>, Refused> {
        let plan_hash = resolved.plan.plan_hash_hex();
        let mut flights = lock(&self.flights);
        if let Some(flight) = flights.get(run_id) {
            return if flight.plan_hash == plan_hash {
                Ok(flight.progress.clone())
            } else {
                Err(other_plan())
            };
        }
        let (sender, progress) = watch::channel(Progress::Preparing);
        flights.insert(
            run_id.to_owned(),
            Flight {
                plan_hash,
                asked_hash: asked_hash.clone(),
                progress: progress.clone(),
            },
        );
        drop(flights);
        let ask = Ask {
            landing: Landing {
                approvals: self.clone(),
                run_id: run_id.to_owned(),
            },
            host: host.clone(),
            caller: caller.clone(),
            resolved: resolved.clone(),
            asked_hash,
            cell,
            progress: sender,
        };
        tokio::spawn(async move {
            let done = Box::pin(ask.settle()).await;
            let done = done.map_err(|refused| match *refused {
                SurfaceResult::Error { error } => error,
                _ => receipts_unavailable(),
            });
            let Ask {
                landing, progress, ..
            } = ask;
            // First off the table: whoever sees the end then reads the receipt as final.
            drop(landing);
            progress.send_replace(Progress::Done(done));
        });
        Ok(progress)
    }

    /// Signs an offer for what the person is asked, answers it with the person's click, and starts it.
    pub async fn start_clicked(
        self: &Arc<Self>,
        request: ActionRequest,
        description: ActionDescription,
    ) -> Result<(StartedExecution, String), Refused> {
        let mut descriptions = Descriptions::new(self);
        descriptions.set(&request.action, &request.args, description)?;
        blocking(self, move |approvals| {
            let offer = approvals.gate.issue_offer(&request, None)?;
            let answer = (approvals.person).answer(&offer, HumanApprovalDecision::Approve);
            let permit = approvals.gate.approve(&offer, &answer, request)?;
            Ok((approvals.gate.start(permit)?, offer.offer_id))
        })
        .await
    }

    /// Records how every call ended. The calls have happened either way.
    pub async fn finish(self: &Arc<Self>, started: Vec<StartedExecution>, ok: bool) {
        let outcome = if ok {
            ExecutionOutcome::Succeeded
        } else {
            ExecutionOutcome::Failed
        };
        let finished = blocking(self, move |_| {
            started
                .into_iter()
                .try_for_each(|call| call.finish(outcome))
        });
        if finished.await.is_err() {
            tracing::warn!("the end of a control run is missing in the audit log");
        }
    }
}

/// Takes the flight off the table when its task ends, also when it panicked.
struct Landing {
    approvals: Arc<Approvals>,
    run_id: String,
}

impl Drop for Landing {
    fn drop(&mut self) {
        lock(&self.approvals.flights).remove(&self.run_id);
    }
}

/// One plan on its way from the agent's call to the receipt.
struct Ask {
    landing: Landing,
    host: Host,
    caller: Caller,
    resolved: Resolved,
    asked_hash: String,
    cell: Option<ActiveCodeCellCall>,
    progress: watch::Sender<Progress>,
}

impl Ask {
    fn approvals(&self) -> &Arc<Approvals> {
        &self.landing.approvals
    }

    async fn settle(&self) -> Result<(), Refused> {
        if already_ran(&self.host, &self.resolved, &self.landing.run_id).await? {
            return Ok(());
        }
        let requester = self.requester().await?;
        let look = Look::take(&self.host, &self.resolved).await;
        look.refuse_blocked()?;
        if let Some((started, lease_id)) = self.leased(&requester, &look).await? {
            return self.run(&look, started, lease_id, None).await;
        }
        self.ask(requester, look).await
    }

    async fn requester(&self) -> Result<ApprovalRequester, Refused> {
        let person = request::person_started(&self.host, &self.caller).await?;
        Ok(ApprovalRequester {
            machine: this_machine(&self.host).node_id,
            thread_id: self.caller.thread_id.clone(),
            run_id: self.caller.run_id.clone(),
            origin: if person {
                AskedBy::PersonStarted
            } else {
                AskedBy::Unattended
            },
        })
    }

    fn plan_request(&self, requester: &ApprovalRequester) -> ActionRequest {
        ActionRequest {
            requester: requester.clone(),
            action: RUN.to_owned(),
            args: json!({
                "planHash": self.resolved.plan.plan_hash_hex(),
                "runId": self.landing.run_id,
            }),
        }
    }

    fn plan_description(
        &self,
        look: &Look,
    ) -> Result<(ControlPlanReview, ActionDescription), Refused> {
        // A person cannot decide about a state nobody could read.
        if let Some(reason) = look.settings.values().find_map(|read| read.as_ref().err()) {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::Unavailable,
                "host_unavailable",
                format!(
                    "A machine of the plan did not answer ({reason}), so nobody was asked and nothing ran."
                ),
                true,
            )));
        }
        let review = review(&self.host, &self.resolved, look);
        let description = ActionDescription {
            risk_class: self.resolved.approval_class(),
            subject: review.plan_hash.clone(),
            display_fields: card::fields(&self.resolved, &review)?,
            sink_digest: None,
            state_revision: look.revision(&self.host, &self.resolved),
        };
        Ok((review, description))
    }

    fn step_request(&self, requester: &ApprovalRequester, index: usize) -> Value {
        json!({ "runId": self.landing.run_id, "run": requester.run_id, "step": self.resolved.plan.steps()[index].id })
    }

    fn describe_grants(
        &self,
        descriptions: &mut Descriptions<'_>,
        requester: &ApprovalRequester,
        grants: &[(usize, Grant)],
        revision: u64,
    ) -> Result<(), Refused> {
        for (index, grant) in grants {
            let description = ActionDescription {
                risk_class: grant.risk,
                subject: grant.subject.clone(),
                display_fields: vec![ApprovalDisplayField {
                    label: grant.action.to_owned(),
                    value: grant.subject.clone(),
                }],
                sink_digest: None,
                state_revision: revision,
            };
            descriptions.set(
                grant.action,
                &self.step_request(requester, *index),
                description,
            )?;
        }
        Ok(())
    }

    /// Starts the plan under leases the person gave this run, when they cover every step above R0. Otherwise nothing is
    /// used and the person is asked.
    async fn leased(
        &self,
        requester: &ApprovalRequester,
        look: &Look,
    ) -> Result<Option<(Vec<StartedExecution>, String)>, Refused> {
        // The lease names what the person allowed. A routine step beside it has its own rule, the settings.write approval
        // of its machine, which nobody asked for here. So the person sees the whole plan.
        let routine = (self.resolved.risks.iter()).any(|c| c.risk == ControlRiskClass::R0Routine);
        let Some(grants) = grants(&self.resolved).filter(|_| !routine) else {
            return Ok(None);
        };
        let approvals = self.approvals();
        let covers = |remaining: &BTreeMap<LeaseKey, u8>| {
            grants.iter().all(|(_, grant)| {
                (remaining.keys())
                    .any(|key| key.action == grant.action && key.subject == grant.subject)
            })
        };
        let standing = approvals.gate.leases();
        let mut standing = standing.iter();
        let Some(lease) =
            standing.find(|lease| lease.offer.requester == *requester && covers(&lease.remaining))
        else {
            return Ok(None);
        };
        let lease_id = lease.terms.lease_id.clone();
        self.check_live().await?;
        let mut descriptions = Descriptions::new(approvals);
        let revision = look.revision(&self.host, &self.resolved);
        self.describe_grants(&mut descriptions, requester, &grants, revision)?;
        let calls: Vec<ActionRequest> = (grants.iter())
            .map(|(index, grant)| ActionRequest {
                requester: requester.clone(),
                action: grant.action.to_owned(),
                args: self.step_request(requester, *index),
            })
            .collect();
        let id = lease_id.clone();
        let started = blocking(approvals, move |approvals| {
            // Every use is taken before the first call starts, so a lease that ends here starts none of them.
            let permits: Result<Vec<_>, _> = (calls.into_iter())
                .map(|call| approvals.gate.use_lease(&id, call))
                .collect();
            (permits?.into_iter())
                .map(|permit| approvals.gate.start(permit))
                .collect::<Result<Vec<_>, _>>()
        });
        // A lease that was revoked or used up in between is no approval, so the person is asked.
        Ok(started.await.ok().map(|started| (started, lease_id)))
    }

    async fn lease_offer(&self, requester: &ApprovalRequester, look: &Look) -> Option<Lease> {
        // A code cell asks for one exact call, and its card takes no longer approval.
        if self.cell.is_some() {
            return None;
        }
        let grants = grants(&self.resolved).filter(|grants| grants.len() <= MAX_LEASE_GRANTS)?;
        let approvals = self.approvals();
        let mut descriptions = Descriptions::new(approvals);
        let revision = look.revision(&self.host, &self.resolved);
        (self.describe_grants(&mut descriptions, requester, &grants, revision)).ok()?;
        let wanted = LeaseRequest {
            requester: requester.clone(),
            plan_hash: self.resolved.plan.plan_hash(),
            grants: (grants.iter())
                .map(|(index, grant)| LeaseGrantRequest {
                    action: grant.action.to_owned(),
                    args: self.step_request(requester, *index),
                    uses: LEASE_USES,
                })
                .collect(),
            ttl_ms: MAX_LEASE_TTL_MS,
        };
        let offered = blocking(approvals, move |approvals| {
            approvals.gate.issue_lease_offer(wanted, None)
        });
        let (offer, terms) = offered.await.ok()?;
        Some(Lease { offer, terms })
    }

    async fn ask(&self, requester: ApprovalRequester, look: Look) -> Result<(), Refused> {
        let approvals = self.approvals();
        let plan = self.plan_request(&requester);
        let (review, description) = self.plan_description(&look)?;
        let risk = description.risk_class;
        let mut descriptions = Descriptions::new(approvals);
        descriptions.set(&plan.action, &plan.args, description)?;
        let offer = {
            let plan = plan.clone();
            blocking(approvals, move |approvals| {
                approvals.gate.issue_offer(&plan, None)
            })
            .await?
        };
        let lease = self.lease_offer(&requester, &look).await;
        let card = card::card(
            &review,
            risk,
            &offer.display_fields,
            lease.as_ref().map(|lease| &lease.offer.display_fields[..]),
        );
        // Before the card opens, so a quick click is not missed.
        let mut wake = self.host.subscribe_secret_events();
        let opened = request::open(
            &self.host,
            &self.caller,
            &card,
            &offer,
            lease.is_some(),
            self.cell.as_ref(),
        );
        let id = match opened.await? {
            Standing::Opened(id) => id,
            Standing::Declined => return Err(declined()),
        };
        self.progress
            .send_replace(Progress::Waiting(Box::new(request::handoff(
                &id, &offer, review,
            ))));
        let answer = request::wait(&self.host, &self.caller.thread_id, &id, &mut wake).await?;
        let decision = match &answer {
            Answer::Resolved(RequestOutcome::Accept | RequestOutcome::AcceptForSession) => {
                HumanApprovalDecision::Approve
            }
            Answer::Resolved(RequestOutcome::Decline) => HumanApprovalDecision::Reject,
            Answer::Resolved(_) => return Err(ended()),
            Answer::Expired => return Err(refused(HumanApprovalError::OfferExpired)),
        };
        self.progress.send_replace(Progress::Running);
        if decision == HumanApprovalDecision::Reject {
            // Uses the offer up and records the answer. It never starts anything.
            let _ = self.approve(&offer, plan, decision).await;
            return Err(declined());
        }
        self.check_live().await?;
        // The state is read again: the approval was for the change the card showed.
        let look = Look::take(&self.host, &self.resolved).await;
        look.refuse_blocked()?;
        let (_, now) = self.plan_description(&look)?;
        descriptions.set(&plan.action, &plan.args, now)?;
        let started = self.approve(&offer, plan, decision).await?;
        let lease_id = match lease {
            Some(lease) if answer == Answer::Resolved(RequestOutcome::AcceptForSession) => {
                self.open_lease(lease).await
            }
            _ => None,
        };
        self.run(&look, vec![started], offer.offer_id, lease_id)
            .await
    }

    async fn approve(
        &self,
        offer: &ActionOffer,
        plan: ActionRequest,
        decision: HumanApprovalDecision,
    ) -> Result<StartedExecution, Refused> {
        let offer = offer.clone();
        blocking(self.approvals(), move |approvals| {
            let answer = approvals.person.answer(&offer, decision);
            let permit = approvals.gate.approve(&offer, &answer, plan)?;
            approvals.gate.start(permit)
        })
        .await
    }

    /// Opens the lease the person chose. The plan runs also when this fails, and later calls ask again.
    async fn open_lease(&self, lease: Lease) -> Option<String> {
        let id = lease.terms.lease_id.clone();
        let opened = blocking(self.approvals(), move |approvals| {
            let answer = (approvals.person).answer(&lease.offer, HumanApprovalDecision::Approve);
            (approvals.gate).accept_lease(&lease.offer, &lease.terms.approved_by(answer))
        });
        opened.await.ok().map(|()| id)
    }

    /// The asking run is live, not archived and not in Plan mode. The fence is let go right away.
    async fn check_live(&self) -> Result<(), Refused> {
        crate::control::gate::check_live_write(&self.host, &self.caller, RUN)
            .await
            .map(drop)
            .map_err(Box::new)
    }

    async fn run(
        &self,
        look: &Look,
        started: Vec<StartedExecution>,
        approval_id: String,
        lease_id: Option<String>,
    ) -> Result<(), Refused> {
        let approvals = self.approvals();
        let running = (approvals.claim(&self.landing.run_id)).ok_or_else(super::still_running)?;
        let mut receipt = new_receipt(
            &self.host,
            &self.resolved,
            self.landing.run_id.clone(),
            self.caller.thread_id.to_string(),
        );
        receipt.approval_id = Some(approval_id);
        receipt.asked_hash = Some(self.asked_hash.clone());
        receipt.lease_id = lease_id;
        let stop = || {
            let stopped = if started.iter().any(StartedExecution::is_revoked) {
                let revoked = human_approval_error_to_surface(HumanApprovalError::LeaseRevoked);
                revoked.error().cloned()
            } else {
                run_ended(&self.host, &self.caller)
            };
            async move { stopped }
        };
        let Finished {
            receipt,
            error,
            saved,
        } = run_steps(
            &self.host,
            &running,
            &self.resolved,
            &look.order,
            receipt,
            stop,
        )
        .await;
        approvals.finish(started, error.is_none()).await;
        match error {
            Some(error) if !receipt.did_something() => Err(Box::new(error.into())),
            _ if !saved => Err(Box::new(SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "unknown_outcome",
                "The plan ran, but GOAT could not write its record (control-runs.json). Check the settings before trying again.",
                false,
            ))),
            _ => Ok(()),
        }
    }
}

fn other_plan() -> Refused {
    Box::new(refusal::conflict(
        "idempotency_mismatch",
        "clientRequestId was already used for another plan. Nothing ran.",
    ))
}

pub(super) fn declined() -> Refused {
    Box::new(refusal::denied(
        "capability_denied",
        "A person declined this plan. Nothing ran. Do not ask for it again in this run.",
    ))
}

fn ended() -> Refused {
    Box::new(refusal::denied(
        "capability_denied",
        "The approval request was closed without a decision. Nothing ran.",
    ))
}

/// Why the rest of a plan does not run once the run that asked for it is over.
pub(super) fn run_ended(host: &Host, caller: &Caller) -> Option<SurfaceError> {
    (!host.caller_live(caller)).then(|| {
        SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "no_active_run",
            "the calling run has ended, so the rest of the plan did not run",
            false,
        )
    })
}

pub(super) fn left_full_access() -> SurfaceError {
    SurfaceError::new(
        ErrorCode::FailedPrecondition,
        "runtime_mode_changed",
        "the thread left full access, so the rest of the plan did not run",
        false,
    )
}

/// Whether run_id already ran this plan. One that may have landed is never sent again, and its id is never given to
/// another plan.
pub(super) async fn already_ran(
    host: &Host,
    resolved: &Resolved,
    run_id: &str,
) -> Result<bool, Refused> {
    let Some(receipt) = receipts::find(host, run_id).await? else {
        return Ok(false);
    };
    if receipt.plan_hash != resolved.plan.plan_hash_hex() {
        return Err(other_plan());
    }
    Ok(receipt.is_settled())
}

/// Waits for the flight of run_id when there is one. Its id belongs to its own arguments until it ends. True means it ended and its receipt is there.
/// A flight comes before any receipt: while it runs, the file already names it.
pub(super) async fn join(
    host: &Host,
    caller: &Caller,
    run_id: &str,
    asked_hash: &str,
) -> Result<bool, Refused> {
    let progress = {
        let approvals = service(host);
        let flights = lock(&approvals.flights);
        match flights.get(run_id) {
            Some(flight) if flight.asked_hash != asked_hash => return Err(other_plan()),
            flight => flight.map(|flight| flight.progress.clone()),
        }
    };
    match progress {
        Some(progress) => follow(host, caller, progress).await.map(|()| true),
        None => Ok(false),
    }
}

/// Gets a plan above R0 decided and sent, once for each run id. Ok means its receipt is there.
pub(super) async fn ensure(
    host: &Host,
    caller: &Caller,
    resolved: &Resolved,
    asked_hash: String,
    run_id: &str,
) -> Result<(), Refused> {
    let cell = crate::mcp::code_run::current_active_code_cell();
    let progress = service(host).flight(host, caller, resolved, asked_hash, run_id, cell)?;
    follow(host, caller, progress).await
}

async fn follow(
    host: &Host,
    caller: &Caller,
    mut progress: watch::Receiver<Progress>,
) -> Result<(), Refused> {
    let in_cell = crate::mcp::code_run::current_active_code_cell().is_some();
    // The run's slot is lent to other threads while the person decides.
    let mut parked = None;
    loop {
        let now = progress.borrow_and_update().clone();
        match now {
            Progress::Done(done) => return done.map_err(|error| Box::new(error.into())),
            // A cell ends here and goes on with the same call once the person answered. That call may come before the
            // answer was read here, and then it waits for the end like any other.
            Progress::Waiting(handoff)
                if in_cell && request::is_open(host, &caller.thread_id, &handoff.handoff_id) =>
            {
                return Err(request::needs_human(*handoff));
            }
            Progress::Waiting(_) if !in_cell && parked.is_none() => {
                parked = host.park_caller(caller);
            }
            Progress::Running => parked = None,
            Progress::Waiting(_) | Progress::Preparing => {}
        }
        if progress.changed().await.is_err() {
            return Err(request::unavailable());
        }
    }
}
