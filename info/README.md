# pemo research info

Source data for building local mocks and sandbox toolchains.

No credentials or tokens are stored here.

- `versions/` -- observed versions and API shapes of the external systems
- `samples/` -- representative build and test stacks for fixture repositories
- `mocks/` -- mock targets and fixture requirements derived from these versions

Purpose: the mocks must answer like the real systems and the sandbox toolchains
must match the build and test stack of the fixture services.
