use serde::{Deserialize, Serialize};

/// Stable identities shared by the server and its clients. Names can change independently.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    #[default]
    Chad,
    Sales,
}

impl Agent {
    pub const ALL: [Self; 2] = [Self::Chad, Self::Sales];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Chad => "chad",
            Self::Sales => "sales",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Chad => "Chad",
            Self::Sales => "Sales",
        }
    }

    pub const fn role(self) -> &'static str {
        match self {
            Self::Chad => "Chief of Staff",
            Self::Sales => "Sales Research",
        }
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl std::str::FromStr for Agent {
    type Err = anyhow::Error;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        Agent::ALL
            .into_iter()
            .find(|agent| agent.id() == id)
            .ok_or_else(|| anyhow::anyhow!("Unknown agent. Choose chad or sales."))
    }
}

/// A syntactically valid key does not imply membership in the current profile.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum AgentId {
    #[default]
    Chad,
    Sales,
    Custom(GeneratedId),
}

// Leave 39 bytes for the prefix and UUID in a scoped Hindsight bank ID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct GeneratedId([u8; 25]);

impl AgentId {
    pub fn generate() -> Self {
        let mut id = [b'a'; 25];
        let random = uuid::Uuid::new_v4().simple();
        id[1..].copy_from_slice(&random.encode_lower(&mut [0; 32]).as_bytes()[..24]);
        Self::Custom(GeneratedId(id))
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Chad => Agent::Chad.id(),
            Self::Sales => Agent::Sales.id(),
            Self::Custom(id) => std::str::from_utf8(&id.0).expect("An agent ID is ASCII."),
        }
    }
}

impl From<Agent> for AgentId {
    fn from(agent: Agent) -> Self {
        match agent {
            Agent::Chad => Self::Chad,
            Agent::Sales => Self::Sales,
        }
    }
}

impl TryFrom<AgentId> for Agent {
    type Error = anyhow::Error;

    fn try_from(id: AgentId) -> Result<Self, Self::Error> {
        id.id().parse()
    }
}

impl std::str::FromStr for AgentId {
    type Err = anyhow::Error;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        match id {
            "chad" => Ok(Self::Chad),
            "sales" => Ok(Self::Sales),
            _ => {
                let bytes: [u8; 25] = id
                    .as_bytes()
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("Invalid agent ID."))?;
                anyhow::ensure!(
                    bytes[0] == b'a'
                        && bytes[1..]
                            .iter()
                            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')),
                    "Invalid agent ID."
                );
                Ok(Self::Custom(GeneratedId(bytes)))
            }
        }
    }
}

impl Serialize for AgentId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id())
    }
}

impl<'de> Deserialize<'de> for AgentId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
