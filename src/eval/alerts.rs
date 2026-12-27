//! Collect alerts on the primary live bar. Host policy spans multiple updates.
use super::{Args, EvalResult, Instance};
use crate::builtins::time;
use study_core::{Alert, AlertFrequency, Span};

impl Instance<'_> {
    pub(super) fn record_alert(&mut self, args: &Args, span: Span) -> EvalResult<()> {
        let Some(tick) = self.market.live else {
            return Ok(());
        };
        let condition = args.name == "alertcondition";
        let frequency = if condition {
            if !args.cond(0) {
                return Ok(());
            }
            AlertFrequency::OncePerBar
        } else {
            match args.text(1).as_deref() {
                Some("all") => AlertFrequency::EveryCall,
                Some("once_per_bar_close") if !tick.confirmed => return Ok(()),
                Some("once_per_bar_close") => AlertFrequency::OnClose,
                Some("once_per_bar") | None => AlertFrequency::FirstPerBar,
                _ => return self.error("invalid alert frequency".to_string(), span),
            }
        };
        if frequency != AlertFrequency::EveryCall
            && self.alerts.iter().any(|a| {
                a.span == span
                    || (frequency == AlertFrequency::FirstPerBar && a.frequency == frequency)
            })
        {
            return Ok(());
        }
        if self.alerts.len() >= Alert::MAX_PER_UPDATE {
            return self.error("too many alerts in one update".to_string(), span);
        }
        let (title, message) = if condition {
            let title = args.text(1).unwrap_or_else(|| "Alert".into()).to_string();
            let message = match args.text(2) {
                Some(template) => self.alert_message(&template, span)?,
                None => String::new(),
            };
            (title, message)
        } else {
            (String::new(), args.text(0).unwrap_or_default().to_string())
        };
        self.alerts.push(Alert {
            span,
            frequency,
            title,
            message,
            sound: None,
        });
        Ok(())
    }

    // Scan the template once. A symbol that contains braces is plain text.
    fn alert_message(&self, mut text: &str, span: Span) -> EvalResult<String> {
        let series = self.market.series;
        let bar = self.env().current();
        let mut out = String::new();
        while let Some((prefix, rest)) = text.split_once("{{")
            && let Some((field, tail)) = rest.split_once("}}")
        {
            out.push_str(prefix);
            let value = match field {
                "ticker" => series.symbol.clone(),
                "interval" => time::period(series.timeframe, self.market.version),
                "open" => bar.open.to_string(),
                "high" => bar.high.to_string(),
                "low" => bar.low.to_string(),
                "close" => bar.close.to_string(),
                "volume" => bar.volume.to_string(),
                "time" => chrono::DateTime::from_timestamp_millis(bar.time)
                    .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
                    .unwrap_or_else(|| "na".into()),
                _ => format!("{{{{{field}}}}}"),
            };
            out.push_str(&value);
            if out.len() > crate::value::MAX_TEXT {
                return self.error(crate::value::text_limit(), span);
            }
            text = tail;
        }
        out.push_str(text);
        if out.len() > crate::value::MAX_TEXT {
            return self.error(crate::value::text_limit(), span);
        }
        Ok(out)
    }
}
