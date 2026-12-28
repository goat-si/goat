//! The live path from the webhook listener to a Hub: the uplink its node holds on this relay right now.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_pen_proto::webhook::{Delivery, EdgeAck, ToNode, encode_frame};

use super::edge::{HubUplink, UplinkClosed, UplinkState};
use super::link::HubReply;
use super::registry::Route;
use crate::room::Room;

/// Finds the room of a node id.
pub(crate) type RoomLookup = Arc<dyn Fn(&str) -> Option<Arc<Room>> + Send + Sync>;

/// [HubUplink] over the relay's own rooms.
pub struct PenHubUplink {
    rooms: RoomLookup,
}

impl PenHubUplink {
    pub(crate) fn new(rooms: RoomLookup) -> Self {
        PenHubUplink { rooms }
    }
}

impl HubUplink for PenHubUplink {
    fn state(&self, route: &Route) -> UplinkState {
        (self.rooms)(&route.hub_node_id)
            .map_or(UplinkState::Offline, |room| room.webhook_state(route))
    }

    fn takes_kept(&self, route: &Route) -> bool {
        let link = (self.rooms)(&route.hub_node_id).and_then(|room| room.webhook_link(route));
        link.is_some_and(|(_, link)| link.takes_kept())
    }

    fn store(
        &self,
        route: Arc<Route>,
        delivery: Delivery,
        kept: Option<String>,
    ) -> BoxFuture<'static, Result<HubReply, UplinkClosed>> {
        let room = (self.rooms)(&route.hub_node_id);
        Box::pin(async move {
            let room = room.ok_or(UplinkClosed)?;
            let (sock, link) = room.webhook_link(&route).ok_or(UplinkClosed)?;
            // One delivery frame at a time: the wait counts against the caller's store deadline.
            let turn = link.turn().await.ok_or(UplinkClosed)?;
            // Dropping the ticket (the deadline passed) forgets the delivery.
            let (ticket, reply) = link.expect().ok_or(UplinkClosed)?;
            let deliver = ToNode::Deliver {
                delivery,
                relay_delivery_id: kept,
            };
            let Some(frame) = encode_frame(ticket.id, &deliver) else {
                return Ok(EdgeAck::Rejected(413).into());
            };
            match room.send_delivery(sock, &link, frame, turn) {
                Ok(true) => reply.await.map_err(|_| UplinkClosed),
                Ok(false) => Err(UplinkClosed),
                Err(()) => Ok(EdgeAck::Rejected(503).into()),
            }
        })
    }
}
