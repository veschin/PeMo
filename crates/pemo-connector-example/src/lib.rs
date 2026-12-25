pub mod types {
    include!("../../../generated/gitlab/types.rs");
}

pub mod client {
    include!("../../../generated/gitlab/client.rs");
}

#[cfg(test)]
mod contract_tests {
    include!("../../../generated/gitlab/contract_tests.rs");
}

pub mod connector;

pub use connector::*;
