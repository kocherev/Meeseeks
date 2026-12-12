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
