use serde::{Deserialize, Serialize};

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
    /// Built-in identities on legacy profiles. Use the current roster for live membership.
    pub const ALL: [Self; 2] = [Self::Chad, Self::Sales];

    pub fn generate() -> Self {
        let mut id = [b'a'; 25];
        let random = uuid::Uuid::new_v4().simple();
        id[1..].copy_from_slice(&random.encode_lower(&mut [0; 32]).as_bytes()[..24]);
        Self::Custom(GeneratedId(id))
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Chad => "chad",
            Self::Sales => "sales",
            Self::Custom(id) => std::str::from_utf8(&id.0).expect("An agent ID is ASCII."),
        }
    }

    /// Fallback when the server has not supplied a label.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Chad => "Chad",
            Self::Sales => "Sales",
            Self::Custom(_) => "Agent",
        }
    }

    pub const fn role(self) -> &'static str {
        match self {
            Self::Chad => "Chief of Staff",
            Self::Sales => "Sales Research",
            Self::Custom(_) => "Assistant",
        }
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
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
