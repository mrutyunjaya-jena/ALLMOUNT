use crate::models::{ActivityEntry, AccountRecord, DriveId, DriveRecord, NodeId, TransferRecord};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum AllmountEvent {
    AccountUpdated(AccountRecord),
    AccountRemoved {
        account_id: crate::AccountId,
    },
    DriveUpdated(DriveRecord),
    DriveRemoved {
        drive_id: DriveId,
    },
    DriveTreeChanged {
        drive_id: DriveId,
        parent_id: Option<NodeId>,
    },
    TransferUpdated(TransferRecord),
    ActivityLogged(ActivityEntry),
}
