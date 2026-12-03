/// How far a walk goes into one node it has read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    Enter,
    Leaf,
    Skip,
}
