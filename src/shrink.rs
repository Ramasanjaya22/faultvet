//! `faultvet shrink`: the oracle that decides whether a crashing file still
//! shows the regression.
//!
//! [`check`] runs a file with the failing and the fixed packages through the
//! same [`Lab`] as `repro`. A file counts when it fails the way the original
//! did, and runs clean once fixed.

use std::path::Path;

use anyhow::Result;

use crate::repro::{faked, same_error, Lab, Plan};

/// What one run of a candidate on both sides showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The same error with the failing packages, none with the fixed ones.
    Holds,
    /// The same error, and the fixed packages fail too.
    FixedFails,
    /// Not the same error with the failing packages.
    Gone,
    /// It raises the error itself, or checks versions.
    Faked(&'static str),
}

impl Verdict {
    pub fn text(self) -> String {
        match self {
            Self::Holds => "the regression holds".into(),
            Self::FixedFails => "the fixed version fails too".into(),
            Self::Gone => "the error is gone".into(),
            Self::Faked(why) => format!("rejected: {why}"),
        }
    }
}

/// The oracle. The fixed side only runs once the failing side matched. With no
/// fixed packages in the plan, the same error is enough.
pub async fn check(plan: &Plan, lab: &dyn Lab, script: &str) -> Result<Verdict> {
    if let Some(why) = faked(plan, script) {
        return Ok(Verdict::Faked(why));
    }
    let broken = lab.run(false, script).await?;
    if !same_error(plan, &broken.output) {
        return Ok(Verdict::Gone);
    }
    if plan.fixed.is_none() {
        return Ok(Verdict::Holds);
    }
    let healthy = lab.run(true, script).await?;
    Ok(if healthy.code == 0 && !same_error(plan, &healthy.output) {
        Verdict::Holds
    } else {
        Verdict::FixedFails
    })
}

// ------------------------------------------------------------------ the report

fn fixed_line(plan: &Plan, verdict: Verdict) -> String {
    match (&plan.fixed, verdict) {
        (None, _) => "not checked, pass --fixed <package version> to compare".into(),
        (Some(fixed), Verdict::Holds) => format!("runs clean with {}", fixed.join(" ")),
        (Some(fixed), _) => format!("not shown to run clean with {}", fixed.join(" ")),
    }
}

pub fn check_text(plan: &Plan, file: &Path, verdict: Verdict) -> String {
    format!(
        "faultvet shrink: {}\nerror    {}\nfile     {}\nwith     {}\nin       {}\nfixed    {}\n",
        verdict.text(),
        plan.signature.core_message,
        file.display(),
        plan.packages.join(" "),
        plan.image,
        fixed_line(plan, verdict),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::repro::{plan, Options, Outcome};

    const SAME: &str = r#"Traceback (most recent call last):
  File "/work/repro.py", line 6, in <module>
  File "/work/site-packages/finta/finta.py", line 1002, in KAMA
    for s, ma, price in zip(sc.iteritems(), sma.shift().iteritems(), ohlc[column].iteritems()):
  File "/work/site-packages/pandas/core/generic.py", line 6204, in __getattr__
    return object.__getattribute__(self, name)
AttributeError: 'Series' object has no attribute 'iteritems'
"#;

    fn the_plan(fixed: bool) -> Plan {
        plan(&Options {
            stderr: SAME.into(),
            packages: vec!["pandas==2.2.0".into(), "finta==1.3".into()],
            fixed: if fixed {
                vec!["pandas==1.5.3".into()]
            } else {
                vec![]
            },
            ..Options::default()
        })
        .unwrap()
    }

    /// `KAMA` fails with the new pandas and works with the old one, unless the
    /// script says `always`.
    struct Fake(Mutex<Vec<bool>>);
    #[async_trait]
    impl Lab for Fake {
        async fn run(&self, fixed: bool, script: &str) -> Result<Outcome> {
            self.0.lock().unwrap().push(fixed);
            let fails = script.contains("KAMA") && (!fixed || script.contains("always"));
            Ok(Outcome {
                code: i32::from(fails),
                output: if fails { SAME.into() } else { String::new() },
            })
        }
    }

    #[tokio::test]
    async fn the_oracle_needs_both_sides() {
        let plan = the_plan(true);
        let lab = Fake(Mutex::default());
        assert_eq!(
            check(&plan, &lab, "TA.KAMA(df)").await.unwrap(),
            Verdict::Holds
        );
        assert_eq!(*lab.0.lock().unwrap(), [false, true]);
        assert_eq!(
            check(&plan, &lab, "TA.KAMA(df) # always").await.unwrap(),
            Verdict::FixedFails
        );
        lab.0.lock().unwrap().clear();
        assert_eq!(
            check(&plan, &lab, "TA.SMA(df)").await.unwrap(),
            Verdict::Gone
        );
        // The fixed side is not run when the failing side did not match.
        assert_eq!(*lab.0.lock().unwrap(), [false]);
        let fake =
            "TA.KAMA(df)\nraise AttributeError(\"'Series' object has no attribute 'iteritems'\")";
        assert!(matches!(
            check(&plan, &lab, fake).await.unwrap(),
            Verdict::Faked(_)
        ));
        // Without --fixed the failing side decides.
        let plan = the_plan(false);
        assert_eq!(
            check(&plan, &lab, "TA.KAMA(df) # always").await.unwrap(),
            Verdict::Holds
        );
    }
}
