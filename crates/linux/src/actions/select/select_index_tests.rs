use super::*;

struct Rows {
    index: i32,
    occupant: &'static str,
    toolkit: &'static str,
    counted: bool,
    writes: std::cell::Cell<usize>,
    counted_reads: std::cell::Cell<usize>,
}

impl Rows {
    fn new(toolkit: &'static str, counted: bool, occupant: &'static str) -> Self {
        Self {
            index: 2,
            occupant,
            toolkit,
            counted,
            writes: Default::default(),
            counted_reads: Default::default(),
        }
    }
}

impl IndexLookup for Rows {
    fn select(&self, index: i32) -> Result<WriteReply, AdapterError> {
        assert_eq!(index, self.index);
        self.writes.set(self.writes.get() + 1);
        Ok(WriteReply::Done)
    }
    fn accessible_indices(&self) -> bool {
        supports_indices(&crate::system::process::toolkit_id::ToolkitId {
            name: Some(self.toolkit.into()),
            version: Some("4.14.5".into()),
        })
    }

    fn counted_indices(&self) -> Result<bool, AdapterError> {
        self.counted_reads.set(self.counted_reads.get() + 1);
        Ok(self.counted)
    }

    fn index(&self, _: &AtspiElement) -> Result<i32, AdapterError> {
        assert!(self.accessible_indices() || self.counted);
        Ok(self.index)
    }
    fn child(&self, index: i32) -> Result<(String, String), AdapterError> {
        assert_eq!(index, self.index);
        Ok((":1.2".into(), self.occupant.into()))
    }
}

fn item() -> AtspiElement {
    AtspiElement::new(":1.2", "/mouse", 7)
}

#[test]
fn selection_writes_only_the_revalidated_row_and_refuses_gtk4_indices() {
    let item = item();
    let valid = Rows::new("Qt", false, "/mouse");
    assert_eq!(write(&valid, &item).unwrap(), WriteReply::Done);
    assert_eq!(valid.writes.get(), 1);
    let replaced = Rows::new("Qt", false, "/appearance");
    let error = write(&replaced, &item).unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleRef);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(replaced.writes.get(), 0);
    let gtk = Rows::new("GTK", false, "/mouse");
    let error = write(&gtk, &item).unwrap_err();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    let details = error.details.unwrap();
    assert_eq!(details["kind"], "selection_index_unproven");
    assert_eq!(details["retryable"], false);
    assert_eq!(gtk.writes.get(), 0);
}

#[test]
fn a_counted_write_never_widens_the_plain_gtk4_refusal() {
    let agreed = Rows::new("GTK", true, "/mouse");
    let error = write(&agreed, &item()).unwrap_err();
    assert_eq!(error.details.unwrap()["kind"], UNPROVEN_INDEX_KIND);
    assert_eq!(agreed.writes.get(), 0);
}

#[test]
fn a_popup_list_takes_the_counted_write_on_the_revalidated_row() {
    let list = Rows::new("GTK", true, "/mouse");
    assert_eq!(write_counted(&list, &item()).unwrap(), WriteReply::Done);
    assert_eq!(list.writes.get(), 1);
    assert_eq!(list.counted_reads.get(), 1);
    let hidden = Rows::new("GTK", false, "/mouse");
    let error = write_counted(&hidden, &item()).unwrap_err();
    assert_eq!(error.details.unwrap()["kind"], UNPROVEN_INDEX_KIND);
    assert_eq!(hidden.writes.get(), 0);
    let moved = Rows::new("GTK", true, "/appearance");
    let error = write_counted(&moved, &item()).unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleRef);
    assert_eq!(moved.writes.get(), 0);
}

#[test]
fn the_toolkit_proof_is_preferred_and_the_count_is_read_only_without_one() {
    let verified = Rows::new("Qt", false, "/mouse");
    assert_eq!(write_counted(&verified, &item()).unwrap(), WriteReply::Done);
    assert_eq!(verified.counted_reads.get(), 0);
    let counted = Rows::new("GTK", true, "/mouse");
    assert_eq!(write_counted(&counted, &item()).unwrap(), WriteReply::Done);
    assert_eq!(counted.counted_reads.get(), 1);
    let plain = Rows::new("GTK", true, "/mouse");
    assert!(write(&plain, &item()).is_err());
    assert_eq!(plain.counted_reads.get(), 0);
}

#[test]
fn each_write_policy_accepts_only_the_index_proof_it_needs() {
    let item = item();
    for (toolkit, accessible) in [("Qt", true), ("GTK", false)] {
        for counted in [false, true] {
            for (occupant, named) in [("/mouse", true), ("/appearance", false)] {
                let plain = Rows::new(toolkit, counted, occupant);
                let plain_result = write(&plain, &item);
                assert_eq!(plain.writes.get(), usize::from(accessible && named));
                assert_eq!(plain_result.is_ok(), accessible && named);
                let counting = Rows::new(toolkit, counted, occupant);
                let counting_result = write_counted(&counting, &item);
                let allowed = accessible || counted;
                assert_eq!(counting.writes.get(), usize::from(allowed && named));
                assert_eq!(counting_result.is_ok(), allowed && named);
                if !allowed {
                    assert_eq!(
                        counting_result.unwrap_err().details.unwrap()["kind"],
                        UNPROVEN_INDEX_KIND
                    );
                }
            }
        }
    }
}

struct Cells {
    transient: bool,
}

impl IndexLookup for Cells {
    fn select(&self, _: i32) -> Result<WriteReply, AdapterError> {
        Ok(WriteReply::Done)
    }
    fn accessible_indices(&self) -> bool {
        true
    }
    fn counted_indices(&self) -> Result<bool, AdapterError> {
        Ok(true)
    }
    fn index(&self, _: &AtspiElement) -> Result<i32, AdapterError> {
        Ok(98_305)
    }
    fn child(&self, _: i32) -> Result<(String, String), AdapterError> {
        Ok((":1.2".into(), "/recreated".into()))
    }
    fn names_item(&self, item: &AtspiElement, child: &(String, String)) -> bool {
        self.transient || (child.0 == item.bus_name() && child.1 == item.path())
    }
}

#[test]
fn a_transient_cell_recreated_at_another_address_is_still_the_child_at_its_index() {
    let item = AtspiElement::new(":1.2", "/original", 7);
    assert_eq!(resolve(&Cells { transient: true }, &item).unwrap(), 98_305);
    let error = resolve(&Cells { transient: false }, &item).unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleRef);
}
