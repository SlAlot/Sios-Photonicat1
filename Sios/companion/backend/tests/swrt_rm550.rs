use wlmb_server::{catalog, radio};

#[test]
fn rm550v_gl_uses_the_551e_parser() {
    let rm550 = catalog::identify("RM550V-GL");
    let rm551 = catalog::identify("rm551e-gl");
    assert_eq!(rm550["parser"], "quectel");
    for field in ["parser", "family", "platform"] {
        assert_eq!(rm550[field], rm551[field]);
    }
}

#[test]
fn swrt_serving_and_secondary_without_repeated_primary() {
    let main = "+QENG: \"servingcell\",\"CONNECT\",\"NR5G-SA\",\"TDD\",001,01,01,101,01,640000,78,12,-85,-6,20";
    let scc = "+QCAINFO: \"SCC\",650000,100M,\"NR5G BAND 78\",2,102";
    for tail in [String::new(), format!("{scc}\n{scc}")] {
        let parsed = radio::parse("quectel", &format!("{main}\n{tail}\nOK")).expect("synthetic report");
        let rows = parsed["carriers"].as_array().expect("carriers");
        assert_eq!(rows.len(), if tail.is_empty() { 1 } else { 2 });
        assert_eq!(rows.iter().filter(|r| r["role"] == "pcc").count(), 1);
        let mut total = 0.;
        for row in rows {
            assert_eq!(row["rat"], "NR");
            total += row["dlBandwidthMHz"].as_f64().expect("width");
        }
        assert_eq!(total, if tail.is_empty() { 100. } else { 200. });
    }
}
