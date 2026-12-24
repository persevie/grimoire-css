//! Compile and order rules for both disk and memory outputs.

use crate::core::{
    CssOptimizer, GrimoireCssError, SourceFile, SourceText,
    config::{TokenLevel, TokenPolicy},
    css_generator::CssGenerator,
    input_limits::exceeded,
    invalid_value::{INVALID_VALUE, spell_value_warning},
    output_budget::{MAX_PREPARED_BYTES, OutputBudget, PROCESS_OUTPUT_BUDGET},
    spell::Spell,
    token_policy::token_finding,
};
use crate::core::{
    css_generator::AnimationDefinitions,
    spell::{ExpansionBudget, MAX_EXPANDED_PIECES},
};
use cssparser::{Parser, ParserInput, Token};
use lightningcss::{
    media_query::{
        MediaCondition, MediaFeature, MediaFeatureComparison, MediaFeatureId, MediaFeatureName,
        MediaFeatureValue, MediaList, Operator, Qualifier,
    },
    stylesheet::ParserOptions,
    values::length::{Length, LengthValue},
};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Copy)]
struct PieceRange {
    start: usize,
    end: usize,
    spell_index: usize,
    placement: PiecePlacement,
}

#[derive(Debug, Clone, Copy)]
enum PiecePlacement {
    Base,
    Media(Option<f32>),
}

fn project_min_width(css: &str) -> Option<f32> {
    let (header, _) = css.trim_start().split_once('{')?;
    let mut input = ParserInput::new(header);
    let mut parser = Parser::new(&mut input);
    if !matches!(parser.next().ok()?, Token::AtKeyword(name) if name.eq_ignore_ascii_case("media"))
    {
        return None;
    }
    let queries = MediaList::parse(&mut parser, &ParserOptions::default()).ok()?;
    media_query_min_width(&queries)
}

pub(crate) fn media_query_min_width(queries: &MediaList<'_>) -> Option<f32> {
    let mut bounds = queries.media_queries.iter().map(|query| {
        if query.qualifier == Some(Qualifier::Not) {
            return None;
        }
        condition_min_width(query.condition.as_ref()?)
    });
    let first = bounds.next()??;
    bounds.try_fold(first, |min, bound| Some(min.min(bound?)))
}

fn condition_min_width(condition: &MediaCondition<'_>) -> Option<f32> {
    match condition {
        MediaCondition::Feature(feature) => feature_min_width(feature),
        MediaCondition::Operation {
            operator,
            conditions,
        } => {
            let mut bounds = conditions.iter().map(condition_min_width);
            match operator {
                Operator::And => bounds.flatten().reduce(f32::max),
                Operator::Or => {
                    let first = bounds.next()??;
                    bounds.try_fold(first, |min, bound| Some(min.min(bound?)))
                }
            }
        }
        _ => None,
    }
}

fn feature_min_width(feature: &MediaFeature<'_>) -> Option<f32> {
    use MediaFeatureComparison::{Equal, GreaterThan, GreaterThanEqual, LessThan, LessThanEqual};
    use MediaFeatureName::Standard;

    let value = match feature {
        MediaFeature::Plain {
            name: Standard(MediaFeatureId::Width),
            value,
        }
        | MediaFeature::Range {
            name: Standard(MediaFeatureId::Width),
            operator: GreaterThan | GreaterThanEqual | Equal,
            value,
        } => value,
        MediaFeature::Interval {
            name: Standard(MediaFeatureId::Width),
            start,
            start_operator: LessThan | LessThanEqual,
            ..
        } => start,
        MediaFeature::Interval {
            name: Standard(MediaFeatureId::Width),
            end,
            end_operator: GreaterThan | GreaterThanEqual,
            ..
        } => end,
        _ => return None,
    };
    let MediaFeatureValue::Length(length) = value else {
        return None;
    };
    let px = match length {
        Length::Value(LengthValue::Em(value) | LengthValue::Rem(value)) => value * 16.0,
        _ => length.to_px()?,
    };
    px.is_finite().then_some(px.max(0.0))
}

pub(crate) struct PreparedRules {
    payload: Arc<SourceText>,
    pieces: Vec<PieceRange>,
    priority: CascadePriority,
    /// The warning about a value of this token, found once with its rules: `invalid_value`
    /// or a token of the token mode.
    value_warning: Option<(&'static str, Box<str>)>,
}

/// Source-neutral cache data: only this raw token's bytes and piece ranges.
pub(super) struct DetachedRules {
    payload: Box<str>,
    pieces: Box<[PieceRange]>,
    priority: CascadePriority,
    value_warning: Option<(&'static str, Box<str>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CascadePriority {
    standalone: bool,
    has_clause: bool,
    coverage: Reverse<usize>,
    /// A declaration group is ordered as a scroll but is not a scroll use. The last
    /// place keeps the order of spells without groups.
    group: bool,
}

impl CascadePriority {
    fn of(spell: &Spell) -> Self {
        use lightningcss::properties::PropertyId;

        let standalone = spell.scroll_spells.is_none();
        let coverage = if standalone {
            match PropertyId::from(spell.component()) {
                PropertyId::All => usize::MAX,
                property => property.longhands().map_or(1, |names| names.len()),
            }
        } else {
            1
        };
        Self {
            standalone,
            has_clause: !spell.clause().is_empty(),
            coverage: Reverse(coverage),
            group: spell.is_declaration_group(),
        }
    }
}

fn cascade_indices<'a>(
    keys: impl Iterator<Item = (CascadePriority, &'a str)>,
) -> impl Iterator<Item = usize> {
    let mut indexed: Vec<_> = keys.enumerate().collect();
    indexed.sort_unstable_by_key(|&(index, key)| (key, index));
    indexed.into_iter().map(|(index, _)| index)
}

impl PreparedRules {
    /// Adds this spell's `@media` conditions and pseudo-classes to an output report.
    /// The code and the text of the warning about a value of this token.
    pub(crate) fn value_warning(&self) -> Option<(&'static str, &str)> {
        self.value_warning
            .as_ref()
            .map(|(code, message)| (*code, message.as_ref()))
    }

    pub(crate) fn report_facts(&self, report: &mut crate::core::build_summary::OutputReport) {
        report.scroll_uses += usize::from(!self.priority.standalone && !self.priority.group);
        for piece in &self.pieces {
            let text = &self.payload.as_str()[piece.start..piece.end];
            match piece.placement {
                PiecePlacement::Base => report.add_rule(text, None, false),
                PiecePlacement::Media(min_width) => {
                    report.add_rule(text, min_width.map(|width| width.round() as u32), true)
                }
            }
        }
    }

    pub(super) fn detached_bytes(&self) -> usize {
        self.pieces
            .iter()
            .map(|piece| piece.end - piece.start)
            .sum::<usize>()
            + self.pieces.len() * size_of::<PieceRange>()
    }
    pub(super) fn detach(&self) -> DetachedRules {
        let bytes = self
            .pieces
            .iter()
            .map(|piece| piece.end - piece.start)
            .sum();
        let mut payload = String::with_capacity(bytes);
        let pieces = self
            .pieces
            .iter()
            .map(|piece| {
                let start = payload.len();
                payload.push_str(&self.payload.as_str()[piece.start..piece.end]);
                PieceRange {
                    start,
                    end: payload.len(),
                    ..*piece
                }
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        DetachedRules {
            payload: payload.into_boxed_str(),
            pieces,
            priority: self.priority,
            value_warning: self.value_warning.clone(),
        }
    }
}
impl DetachedRules {
    pub(super) fn prepare(&self) -> Result<PreparedRules, GrimoireCssError> {
        self.prepare_with_budget(&PROCESS_OUTPUT_BUDGET)
    }
    fn prepare_with_budget(
        &self,
        budget: &Arc<OutputBudget>,
    ) -> Result<PreparedRules, GrimoireCssError> {
        let charge = self.payload.len()
            + self.pieces.len() * size_of::<PieceRange>()
            + size_of::<PreparedRules>();
        let reservation = budget.reserve(charge)?;
        Ok(PreparedRules {
            payload: Arc::new(SourceText::prepared(
                self.payload.clone(),
                reservation,
                None,
            )),
            pieces: self.pieces.to_vec(),
            priority: self.priority,
            value_warning: self.value_warning.clone(),
        })
    }
}

pub(crate) struct PreparedRuleUse<'rules> {
    pub rules: &'rules PreparedRules,
    pub token: &'rules str,
    pub span: (usize, usize),
    pub source: Option<&'rules Arc<SourceFile>>,
}

struct CssOrigin<'source> {
    span: (usize, usize),
    source: Option<&'source Arc<SourceFile>>,
    raw: &'source str,
}

#[derive(Debug, Clone)]
struct MediaEntry {
    min_width: Option<f32>,
    start: usize,
    end: usize,
    spell_index: usize,
}

/// Core CSS builder that handles spell compilation and optimization
pub struct CssBuilder<'a> {
    css_generator: CssGenerator<'a>,
    optimizer: &'a dyn CssOptimizer,
    expansion: Mutex<ExpansionBudget>,
    ambient_expansion: Mutex<ExpansionBudget>,
    /// The area and clause names of the project.
    names: &'a crate::core::ProjectNames,
    /// The token mode of the project.
    tokens: &'a TokenPolicy,
}

/// A builder without the config key `tokens`: the mode is off.
static NO_TOKENS: TokenPolicy = TokenPolicy {
    level: TokenLevel::Off,
    also: Vec::new(),
    except: Vec::new(),
};

impl<'a> CssBuilder<'a> {
    /// Sets the token mode of the project and checks its property names.
    pub(crate) fn with_tokens(mut self, tokens: &'a TokenPolicy) -> Result<Self, GrimoireCssError> {
        tokens.check()?;
        self.tokens = tokens;
        Ok(self)
    }

    /// The warning about a value of `spell`: a value that the parser does not read comes
    /// before a literal of the token mode.
    fn value_warning(&self, spell: &Spell) -> Option<(&'static str, Box<str>)> {
        let variables = self.css_generator.declared();
        spell_value_warning(spell, variables)
            .map(|message| (INVALID_VALUE, message))
            .or_else(|| {
                (self.tokens.level == TokenLevel::Warn)
                    .then(|| token_finding(spell, self.tokens, variables))
                    .flatten()
            })
            .map(|(code, message)| (code, message.into_boxed_str()))
    }

    /// Sets the tokens that the project declares in CSS and checks that no config variable
    /// has the name of one.
    pub(crate) fn with_css_tokens(
        mut self,
        css_tokens: &'a crate::core::css_tokens::CssTokens,
    ) -> Result<Self, GrimoireCssError> {
        css_tokens.check_against(self.css_generator.declared().variables)?;
        self.css_generator = self.css_generator.with_css_tokens(css_tokens);
        Ok(self)
    }

    /// With the level `error`, a literal stops every generation of CSS.
    fn check_tokens(&self, spell: &Spell) -> Result<(), GrimoireCssError> {
        if self.tokens.level != TokenLevel::Error {
            return Ok(());
        }
        match token_finding(spell, self.tokens, self.css_generator.declared()) {
            None => Ok(()),
            Some((_, message)) => Err(GrimoireCssError::CompileError {
                message,
                span: spell.span,
                label: "The config \"tokens\" does not allow this value".to_string(),
                help: None,
                source_file: spell.source.clone(),
            }),
        }
    }

    /// Sets the area and clause names of the project and checks that each value makes valid CSS
    pub(crate) fn with_names(
        mut self,
        names: &'a crate::core::ProjectNames,
    ) -> Result<Self, GrimoireCssError> {
        names.check()?;
        for (key, token) in names.probes() {
            let invalid = |reason: String| {
                GrimoireCssError::InvalidInput(format!(
                    "Config key \"{key}\": the value does not make valid CSS. {reason}"
                ))
            };
            let first_line = |error: GrimoireCssError| {
                error
                    .to_string()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string()
            };
            let spell = Spell::new(&token, &HashSet::new(), &None, (0, token.len()), None)
                .map_err(|error| invalid(first_line(error)))?
                .ok_or_else(|| invalid(String::new()))?;
            let (css, _) = self
                .build_joined_css_and_pieces(&[spell])
                .map_err(|error| invalid(first_line(error)))?;
            self.optimizer
                .validate(&css)
                .map_err(|error| invalid(first_line(error)))?;
        }
        self.names = names;
        Ok(self)
    }

    pub(crate) fn begin_build(&self) -> Result<(), GrimoireCssError> {
        *self.expansion.lock().map_err(|_| {
            GrimoireCssError::RuntimeError("Expansion budget lock is poisoned".into())
        })? = ExpansionBudget::new(MAX_EXPANDED_PIECES);
        *self.ambient_expansion.lock().map_err(|_| {
            GrimoireCssError::RuntimeError("Ambient expansion budget lock is poisoned".into())
        })? = ExpansionBudget::new(MAX_EXPANDED_PIECES);
        Ok(())
    }

    /// The index checks plain declarations. Use the build settings to check
    /// selectors, areas, scroll expansions and values the generator rewrites.
    pub(super) fn ambient_problem(
        &self,
        raw: &str,
        span: (usize, usize),
        shared: &HashSet<String>,
        scrolls: &Option<HashMap<String, crate::core::ScrollDefinition>>,
        source: &Arc<SourceFile>,
    ) -> Result<Option<String>, GrimoireCssError> {
        if shared.contains(raw) || !Spell::ambient_needs_generation(raw, scrolls) {
            return Ok(None);
        }
        let check = || {
            // Rejected scrolls also consume validation work. Share one existing
            // expansion ceiling across all probes in this build.
            let spell = {
                let mut budget = self.ambient_expansion.lock().map_err(|_| {
                    GrimoireCssError::RuntimeError(
                        "Ambient expansion budget lock is poisoned".into(),
                    )
                })?;
                Spell::new_impl(raw, shared, scrolls, self.names, span, None, &mut budget)?
            };
            let Some(spell) = spell else {
                return Ok(());
            };
            let (css, _) = self.build_joined_css_and_pieces(&[spell])?;
            self.optimizer.validate(&css)
        };
        match check() {
            Ok(()) => Ok(None),
            Err(
                error @ (GrimoireCssError::InvalidInput(_)
                | GrimoireCssError::InvalidSpellFormat { .. }
                | GrimoireCssError::CompileError { .. }
                | GrimoireCssError::OptimizationError(_)),
            ) => Ok(Some(format!(
                "'{raw}' is outside a class attribute and does not build, so the build ignores it. {}",
                error.to_string().lines().next().unwrap_or_default()
            ))),
            Err(error) => Err(error.with_source(source.clone())),
        }
    }

    pub(crate) fn expand_classes(
        &self,
        classes: Vec<(String, (usize, usize))>,
        shared: &std::collections::HashSet<String>,
        scrolls: &Option<std::collections::HashMap<String, crate::core::ScrollDefinition>>,
        source: Option<Arc<SourceFile>>,
    ) -> Result<Vec<Spell>, GrimoireCssError> {
        let mut budget = self.expansion.lock().map_err(|_| {
            GrimoireCssError::RuntimeError("Expansion budget lock is poisoned".into())
        })?;
        Spell::generate_spells_with_budget(
            classes,
            shared,
            scrolls,
            self.names,
            source,
            &mut budget,
        )
    }

    pub(super) fn expand_with_costs(
        &self,
        classes: Vec<(String, (usize, usize))>,
        shared: &std::collections::HashSet<String>,
        scrolls: &Option<std::collections::HashMap<String, crate::core::ScrollDefinition>>,
        source: Option<Arc<SourceFile>>,
    ) -> Result<(Vec<Spell>, Vec<usize>), GrimoireCssError> {
        let mut budget = self.expansion.lock().map_err(|_| {
            GrimoireCssError::RuntimeError("Expansion budget lock is poisoned".into())
        })?;
        let mut costs = Vec::new();
        let spells = Spell::generate_spells_with_costs(
            classes,
            shared,
            scrolls,
            self.names,
            source,
            &mut budget,
            Some(&mut costs),
        )?;
        Ok((spells, costs))
    }
    pub(super) fn charge_cached(
        &self,
        cost: usize,
        span: (usize, usize),
        source: &Option<Arc<SourceFile>>,
    ) -> Result<(), GrimoireCssError> {
        self.expansion
            .lock()
            .map_err(|_| {
                GrimoireCssError::RuntimeError("Expansion budget lock is poisoned".into())
            })?
            .charge(cost, span, source)
    }

    pub(crate) fn optimizer_settings_identity(&self) -> Option<String> {
        self.optimizer.settings_identity()
    }

    pub fn new<O: CssOptimizer>(
        optimizer: &'a O,
        variables: &'a Option<Vec<(String, String)>>,
        custom_animations: impl Into<AnimationDefinitions<'a>>,
    ) -> Result<Self, GrimoireCssError> {
        let css_generator = CssGenerator::new(variables, custom_animations)?;

        Ok(Self {
            css_generator,
            optimizer,
            expansion: Mutex::new(ExpansionBudget::new(MAX_EXPANDED_PIECES)),
            ambient_expansion: Mutex::new(ExpansionBudget::new(MAX_EXPANDED_PIECES)),
            names: crate::core::ProjectNames::none(),
            tokens: &NO_TOKENS,
        })
    }

    /// Memory-efficient variant that returns a single joined CSS string.
    pub fn combine_spells_to_css_string(
        &self,
        spells: &[Spell],
    ) -> Result<String, GrimoireCssError> {
        let (raw_css, pieces) = self.build_joined_css_and_pieces(spells)?;
        self.validate_or_isolate(spells, &raw_css, &pieces)?;
        Ok(raw_css)
    }

    /// Builds and returns optimized CSS in one step.
    ///
    /// This avoids the common `validate()` then `optimize()` double-parse on the success path.
    /// On failure, it still performs rule isolation to produce a precise, spell-linked error.
    pub fn combine_spells_to_optimized_css_string(
        &self,
        spells: &[Spell],
    ) -> Result<String, GrimoireCssError> {
        let order = cascade_indices(
            spells
                .iter()
                .map(|spell| (CascadePriority::of(spell), spell.raw_spell.as_str())),
        );
        let (raw_css, pieces) = self.build_ordered_css_and_pieces(spells, order, true)?;

        match self.optimizer.optimize(&raw_css) {
            Ok(css) => Ok(css),
            Err(optimize_err) => match self.validate_or_isolate(spells, &raw_css, &pieces) {
                // Optimization may fail even if parsing succeeds (e.g. minify stage).
                Ok(()) => Err(optimize_err),
                Err(isolated_err) => Err(isolated_err),
            },
        }
    }

    /// Preserve the generated/validated result before releasing its original source.
    pub(crate) fn prepare_rules(
        &self,
        spells: &[Spell],
    ) -> Result<Vec<PreparedRules>, GrimoireCssError> {
        self.prepare_rules_with_budget(spells, &PROCESS_OUTPUT_BUDGET)
    }

    fn prepare_rules_with_budget(
        &self,
        spells: &[Spell],
        budget: &Arc<OutputBudget>,
    ) -> Result<Vec<PreparedRules>, GrimoireCssError> {
        self.prepare_batch(spells, budget, true)
    }

    pub(super) fn prepare_unvalidated(
        &self,
        spells: &[Spell],
    ) -> Result<Vec<PreparedRules>, GrimoireCssError> {
        self.prepare_batch(spells, &PROCESS_OUTPUT_BUDGET, false)
    }

    fn prepare_batch(
        &self,
        spells: &[Spell],
        budget: &Arc<OutputBudget>,
        validate: bool,
    ) -> Result<Vec<PreparedRules>, GrimoireCssError> {
        if spells.is_empty() {
            return Ok(Vec::new());
        }
        // Keep each scroll's equal-priority pieces in authored order before
        // splitting the batch into source-neutral rules for the cache.
        let (raw_css, pieces) = self.build_ordered_css_and_pieces(spells, 0..spells.len(), true)?;
        if validate {
            self.validate_or_isolate(spells, &raw_css, &pieces)?;
        }
        let charge = spells
            .len()
            .checked_mul(size_of::<PreparedRules>())
            .and_then(|rules| {
                pieces
                    .len()
                    .checked_mul(size_of::<PieceRange>())
                    .and_then(|ranges| rules.checked_add(ranges))
            })
            .and_then(|metadata| raw_css.len().checked_add(metadata))
            .ok_or_else(|| exceeded("prepared output bytes", MAX_PREPARED_BYTES, (0, 0)))?;
        let reservation = budget.reserve(charge)?;
        let mut capacities = vec![0usize; spells.len()];
        for piece in &pieces {
            capacities[piece.spell_index] += 1;
        }
        let payload = Arc::new(SourceText::prepared(
            raw_css.into_boxed_str(),
            reservation,
            None,
        ));
        let mut prepared: Vec<_> = capacities
            .into_iter()
            .zip(spells)
            .map(|(capacity, spell)| PreparedRules {
                payload: payload.clone(),
                pieces: Vec::with_capacity(capacity),
                priority: CascadePriority::of(spell),
                value_warning: self.value_warning(spell),
            })
            .collect();
        for piece in pieces {
            prepared[piece.spell_index].pieces.push(piece);
        }
        Ok(prepared)
    }

    pub(crate) fn combine_prepared_to_optimized_css_string(
        &self,
        uses: &[PreparedRuleUse<'_>],
    ) -> Result<String, GrimoireCssError> {
        let mut base_css = String::new();
        let mut base_pieces = Vec::new();
        let mut media_css = String::new();
        let mut media_entries = Vec::new();
        let order = cascade_indices(
            uses.iter()
                .map(|rule_use| (rule_use.rules.priority, rule_use.token)),
        );
        for spell_index in order {
            let rule_use = &uses[spell_index];
            for piece in &rule_use.rules.pieces {
                let text = &rule_use.rules.payload.as_str()[piece.start..piece.end];
                if let PiecePlacement::Media(min_width) = piece.placement {
                    let start = media_css.len();
                    media_css.push_str(text);
                    media_entries.push(MediaEntry {
                        min_width,
                        start,
                        end: media_css.len(),
                        spell_index,
                    });
                } else {
                    let start = base_css.len();
                    base_css.push_str(text);
                    base_pieces.push(PieceRange {
                        start,
                        end: base_css.len(),
                        spell_index,
                        placement: PiecePlacement::Base,
                    });
                }
            }
        }
        let (raw_css, pieces) =
            Self::finish_css(base_css, base_pieces, media_css, media_entries, true);
        match self.optimizer.optimize(&raw_css) {
            Ok(css) => Ok(css),
            Err(optimize_error) => {
                self.validate_or_isolate_origins(&raw_css, &pieces, uses.len(), |index| {
                    CssOrigin {
                        span: uses[index].span,
                        source: uses[index].source,
                        raw: uses[index].token,
                    }
                })?;
                Err(optimize_error)
            }
        }
    }

    pub fn optimize_css(&self, raw_css: &str) -> Result<String, GrimoireCssError> {
        self.optimizer.optimize(raw_css)
    }

    fn create_compile_error(
        &self,
        origin: CssOrigin<'_>,
        error: GrimoireCssError,
    ) -> GrimoireCssError {
        let help = if let Some(fixed) = Spell::escaped_media_comparison_fix(origin.raw) {
            format!("Write literal comparison operators in the media area.\nCorrect: {fixed}")
        } else if let Some(fixed) = Spell::bracketed_selector_clause_fix(origin.raw) {
            format!(
                "Remove the outer square brackets from the selector clause. Use square brackets for attributes such as [id=name].\nCorrect: {fixed}"
            )
        } else if let Some(area) = self.invalid_media_area(origin.raw) {
            format!(
                "The media area '{area}' is invalid.\n\
Put each condition in parentheses. Join conditions with '_and_' or '_or_'.\n\
For example, write (width>=30rem)_and_(orientation:landscape)__gap:8px.\n\
For a width range, write (30rem<=width<60rem)__gap:8px."
            )
        } else {
            "The spell makes CSS that is not valid. Make sure that the value is valid CSS for the property.\n\
Write '_' for each space in the value and '|_' for an underscore."
                .to_string()
        };
        GrimoireCssError::CompileError {
            message: format!("Invalid CSS generated: {}", error),
            span: origin.span,
            label: "This spell generated invalid CSS".to_string(),
            help: Some(help),
            source_file: origin.source.cloned(),
        }
    }

    fn invalid_media_area<'raw>(&self, raw: &'raw str) -> Option<&'raw str> {
        let area = Spell::raw_area(raw);
        if area.is_empty() {
            return None;
        }

        Spell::area_parts(area).into_iter().find(|part| {
            let is_media = part.strip_prefix('@').map_or_else(
                || part.contains('('),
                |rule| {
                    rule.split(['_', '(', '/'])
                        .next()
                        .is_some_and(|name| name.eq_ignore_ascii_case("media"))
                },
            );
            if !is_media {
                return false;
            }
            // Use a known-good rule so a selector or value error cannot be attributed to the area.
            let css = self
                .css_generator
                .wrap_base_css_with_media_query(part, ".probe{color:red}");
            matches!(
                self.optimizer.validate(&css),
                Err(GrimoireCssError::OptimizationError(_))
            )
        })
    }

    fn scroll_error(
        &self,
        invocation: &Spell,
        terminal: Option<&Spell>,
        error: GrimoireCssError,
    ) -> GrimoireCssError {
        let chain: Vec<_> = std::iter::once(invocation.component())
            .chain(
                terminal
                    .into_iter()
                    .flat_map(|s| s.selector_layers().map(|layer| layer.invocation.as_ref())),
            )
            .collect();
        let context = format!(
            "Scroll chain: {chain:?}. Terminal: {:?}",
            terminal.map(|s| s.raw_spell.as_str())
        );
        match error {
            GrimoireCssError::CompileError {
                message,
                label,
                help,
                ..
            } => GrimoireCssError::CompileError {
                message,
                label,
                help: Some(format!("{}\n{context}", help.unwrap_or_default())),
                span: invocation.span,
                source_file: invocation.source.clone(),
            },
            GrimoireCssError::InvalidInput(message) => self.create_compile_error(
                CssOrigin {
                    span: invocation.span,
                    source: invocation.source.as_ref(),
                    raw: &invocation.raw_spell,
                },
                GrimoireCssError::InvalidInput(format!("{context}: {message}")),
            ),
            other => {
                let other = match other {
                    GrimoireCssError::ResourceLimit {
                        resource, limit, ..
                    } => exceeded(resource, limit, invocation.span),
                    other => other,
                };
                match &invocation.source {
                    Some(source) => other.with_source(source.clone()),
                    None => other,
                }
            }
        }
    }

    fn build_joined_css_and_pieces(
        &self,
        spells: &[Spell],
    ) -> Result<(String, Vec<PieceRange>), GrimoireCssError> {
        self.build_ordered_css_and_pieces(spells, 0..spells.len(), false)
    }

    fn build_ordered_css_and_pieces(
        &self,
        spells: &[Spell],
        order: impl Iterator<Item = usize>,
        media_by_header: bool,
    ) -> Result<(String, Vec<PieceRange>), GrimoireCssError> {
        use once_cell::sync::Lazy;

        // The lower width bound of a media query, in px, orders the blocks: an area is
        // `(min-width: 768px)` and a custom area can be `(width>=900px)`; em and rem are 16px.
        static MIN_WIDTH_RE: Lazy<regex::Regex> = Lazy::new(|| {
            regex::Regex::new(
                r"\(\s*(?:min-width\s*:|width\s*>=)\s*(\d+(?:\.\d+)?)(px|em|rem)\s*\)",
            )
            .unwrap()
        });

        fn legacy_min_width(re: &regex::Regex, s: &str) -> Option<f32> {
            let head = s.split('{').next()?;
            // `@container (width>=480px)` is not a width of the window.
            if !head.trim_start().starts_with("@media") {
                return None;
            }
            let cap = re.captures(head)?;
            let value = cap.get(1)?.as_str().parse::<f64>().ok()?;
            let px = if &cap[2] == "px" { value } else { value * 16.0 };
            Some((px.round() as u32) as f32)
        }

        let min_width = |text: &str| {
            if media_by_header {
                project_min_width(text)
            } else {
                legacy_min_width(&MIN_WIDTH_RE, text)
            }
        };
        let mut base_css = String::new();
        let mut base_pieces: Vec<PieceRange> = Vec::new();

        let mut media_css = String::new();
        let mut media_entries: Vec<MediaEntry> = Vec::new();

        // One rule goes to the base part or to the media part, so that areas follow base rules.
        let mut push_rule = |text: &str, spell_index: usize, base_only: bool| {
            if !base_only && text.trim_start().starts_with('@') {
                let start = media_css.len();
                media_css.push_str(text);
                media_entries.push(MediaEntry {
                    min_width: min_width(text),
                    start,
                    end: media_css.len(),
                    spell_index,
                });
            } else {
                let start = base_css.len();
                base_css.push_str(text);
                base_pieces.push(PieceRange {
                    start,
                    end: base_css.len(),
                    spell_index,
                    placement: PiecePlacement::Base,
                });
            }
        };

        for spell_index in order {
            let spell = &spells[spell_index];
            self.check_tokens(spell)?;
            match &spell.scroll_spells {
                Some(ss) if !ss.is_empty() => {
                    // Inside the area of `md__chip`: the base spells first, then areas by width.
                    let mut area_base = String::new();
                    let mut area_media = Vec::new();

                    let base = self
                        .css_generator
                        .generate_css_class_name(&spell.raw_spell, spell.clause())
                        .map_err(|error| self.scroll_error(spell, None, error))?
                        .1;
                    let mut selector_cache =
                        crate::core::selector_composition::SelectorCache::new(base);
                    for s in ss {
                        let identity = s
                            .selector_prefixes
                            .as_ref()
                            .map_or(0, |p| Arc::as_ptr(p) as usize);
                        let layers = std::iter::once(spell.clause())
                            .chain(s.selector_layers().map(|layer| layer.clause.as_ref()))
                            .chain(std::iter::once(s.clause()));
                        let selector = selector_cache
                            .render(identity, s.clause(), layers)
                            .map_err(|error| self.scroll_error(spell, Some(s), error))?
                            .to_owned();
                        if let Some(css) = self
                            .css_generator
                            .generate_css_with_selector(s, Some(selector))
                            .map_err(|error| self.scroll_error(spell, Some(s), error))?
                        {
                            let updated_css = css.0;

                            if spell.area().is_empty() {
                                push_rule(&updated_css, spell_index, false);
                            } else if updated_css.trim_start().starts_with('@') {
                                area_media.push((min_width(&updated_css), updated_css));
                            } else {
                                area_base.push_str(&updated_css);
                            }

                            if let Some(additional_css) = css.2 {
                                push_rule(&additional_css, spell_index, true);
                            }
                        }
                    }

                    if !spell.area().is_empty() {
                        area_media.sort_by(|(a, _), (b, _)| {
                            a.unwrap_or(f32::INFINITY)
                                .total_cmp(&b.unwrap_or(f32::INFINITY))
                        });
                        for (_, text) in &area_media {
                            area_base.push_str(text);
                        }
                        let wrapped = self
                            .css_generator
                            .wrap_base_css_with_media_query(spell.area(), &area_base);
                        push_rule(&wrapped, spell_index, false);
                    }
                }
                _ => {
                    if let Some(css) = self.css_generator.generate_css(spell)? {
                        push_rule(&css.0, spell_index, false);

                        if let Some(additional_css) = css.2 {
                            push_rule(&additional_css, spell_index, true);
                        }
                    }
                }
            }
        }

        Ok(Self::finish_css(
            base_css,
            base_pieces,
            media_css,
            media_entries,
            media_by_header,
        ))
    }

    fn finish_css(
        base_css: String,
        base_pieces: Vec<PieceRange>,
        media_css: String,
        mut media_entries: Vec<MediaEntry>,
        media_by_header: bool,
    ) -> (String, Vec<PieceRange>) {
        // Preserve the existing sort keys and stable ordering for equal keys.
        // Then other `@media` in a stable text order, then other at-rules in written order.
        let text = |entry: &MediaEntry| &media_css[entry.start..entry.end];
        let is_media = |entry: &MediaEntry| text(entry).starts_with("@media");
        let media_key = |entry: &MediaEntry| {
            let css = text(entry);
            if media_by_header {
                css.split_once('{').map_or(css, |(header, _)| header)
            } else {
                css
            }
        };
        media_entries.sort_by(|a, b| match (a.min_width, b.min_width) {
            (Some(aw), Some(bw)) => aw.total_cmp(&bw),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => match (is_media(a), is_media(b)) {
                (true, true) => media_key(a).cmp(media_key(b)),
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                (false, false) => std::cmp::Ordering::Equal,
            },
        });

        // Final output: base rules, then sorted media queries.
        let mut raw_css = base_css;
        let mut pieces = base_pieces;

        raw_css.reserve(media_css.len());

        for m in media_entries {
            let start = raw_css.len();
            raw_css.push_str(&media_css[m.start..m.end]);
            let end = raw_css.len();
            pieces.push(PieceRange {
                start,
                end,
                spell_index: m.spell_index,
                placement: PiecePlacement::Media(m.min_width),
            });
        }

        (raw_css, pieces)
    }

    fn validate_or_isolate(
        &self,
        spells: &[Spell],
        raw_css: &str,
        pieces: &[PieceRange],
    ) -> Result<(), GrimoireCssError> {
        self.validate_or_isolate_origins(raw_css, pieces, spells.len(), |index| CssOrigin {
            span: spells[index].span,
            source: spells[index].source.as_ref(),
            raw: &spells[index].raw_spell,
        })
    }

    fn validate_or_isolate_origins<'source>(
        &self,
        raw_css: &str,
        pieces: &[PieceRange],
        origin_count: usize,
        origin: impl Fn(usize) -> CssOrigin<'source>,
    ) -> Result<(), GrimoireCssError> {
        if pieces.is_empty() {
            return Ok(());
        }

        if let Err(e) = self.optimizer.validate(raw_css) {
            if let Some((spell_index, rule_error)) = self.find_first_invalid_piece(raw_css, pieces)
            {
                return Err(self.create_compile_error(origin(spell_index), rule_error));
            }

            if origin_count > 0 {
                return Err(self.create_compile_error(origin(0), e));
            }
            return Err(e);
        }

        Ok(())
    }

    /// Returns the first invalid piece in source order (by spell index), if any.
    fn find_first_invalid_piece(
        &self,
        raw_css: &str,
        pieces: &[PieceRange],
    ) -> Option<(usize, GrimoireCssError)> {
        if pieces.is_empty() {
            return None;
        }

        // If the entire slice validates, nothing to isolate.
        let full_start = pieces.first()?.start;
        let full_end = pieces.last()?.end;
        if self
            .optimizer
            .validate(&raw_css[full_start..full_end])
            .is_ok()
        {
            return None;
        }

        if pieces.len() == 1 {
            let p = pieces[0];
            let rule_error = self.optimizer.validate(&raw_css[p.start..p.end]).err()?;
            return Some((p.spell_index, rule_error));
        }

        let mid = pieces.len() / 2;
        let (left, right) = pieces.split_at(mid);

        let left_start = left.first()?.start;
        let left_end = left.last()?.end;
        if self
            .optimizer
            .validate(&raw_css[left_start..left_end])
            .is_err()
        {
            return self.find_first_invalid_piece(raw_css, left);
        }

        self.find_first_invalid_piece(raw_css, right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::LightningCssOptimizer;
    use std::collections::HashSet;

    #[test]
    fn composed_selector_depth_limit_reaches_the_final_css_parser_safely() {
        let clause = format!("{}&{}", ":not(".repeat(64), ")".repeat(64));
        let scrolls = Some(HashMap::from([
            (
                "inner".into(),
                crate::core::ScrollDefinition {
                    spells: vec![format!("{{{clause}}}color:red")],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
            (
                "outer".into(),
                crate::core::ScrollDefinition {
                    spells: vec![format!("{{{clause}}}inner")],
                    spells_by_args: None,
                    declared_property: false,
                },
            ),
        ]));
        let spell = Spell::new("outer", &HashSet::new(), &scrolls, (0, 5), None)
            .unwrap()
            .unwrap();
        let optimizer = LightningCssOptimizer::plain();
        let variables = None;
        let animations = HashMap::<String, String>::new();
        let builder = CssBuilder::new(&optimizer, &variables, &animations).unwrap();
        let css = builder
            .combine_spells_to_optimized_css_string(&[spell])
            .unwrap();
        assert_eq!(css.matches(":not(").count(), 128);
    }

    #[test]
    fn invalid_scroll_clause_keeps_invocation_span_and_definition_fix() {
        let content = "\n\n<div class=\"chip\"></div>";
        let source = Arc::new(SourceFile::new(None, "input.html".into(), content.into()).unwrap());
        let span = (content.find("chip").unwrap(), 4);
        let scrolls = Some(HashMap::from([(
            "chip".into(),
            crate::core::ScrollDefinition {
                spells: vec!["{:hover_._x}color:red".into()],
                spells_by_args: None,
                declared_property: false,
            },
        )]));
        let spell = Spell::new(
            "chip",
            &HashSet::new(),
            &scrolls,
            span,
            Some(source.clone()),
        )
        .unwrap()
        .unwrap();
        let optimizer = LightningCssOptimizer::plain();
        let variables = None;
        let animations = HashMap::<String, String>::new();
        let builder = CssBuilder::new(&optimizer, &variables, &animations).unwrap();
        let error = builder
            .combine_spells_to_optimized_css_string(&[spell])
            .unwrap_err();
        let GrimoireCssError::CompileError {
            span: actual,
            source_file: Some(actual_source),
            help: Some(help),
            ..
        } = error
        else {
            panic!("{error:?}");
        };
        assert_eq!(actual, span);
        assert!(Arc::ptr_eq(&actual_source, &source));
        assert!(help.contains("{:hover_.x}color:red"), "{help}");
    }

    fn spells(raw: &[&str], source: Option<Arc<SourceFile>>) -> Vec<Spell> {
        raw.iter()
            .enumerate()
            .map(|(index, raw)| {
                Spell::new(
                    raw,
                    &HashSet::new(),
                    &None,
                    (index * 20, raw.len()),
                    source.clone(),
                )
                .unwrap()
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn detached_cache_ownership_releases_output_quota_and_hits_readmit_before_copy() {
        let optimizer = LightningCssOptimizer::new_from("defaults").unwrap();
        let animations = std::collections::HashMap::<String, String>::new();
        let builder = CssBuilder::new(&optimizer, &None, &animations).unwrap();
        let budget = Arc::new(OutputBudget::new(4096));
        let rules = builder
            .prepare_rules_with_budget(&spells(&["color:red", "color:blue"], None), &budget)
            .unwrap();
        let detached = rules[0].detach();
        assert!(budget.reserve(4096).is_err());
        drop(rules);
        // Detached data survives but does not retain any original output lease.
        drop(budget.reserve(4096).unwrap());
        let exact = detached.payload.len()
            + detached.pieces.len() * size_of::<PieceRange>()
            + size_of::<PreparedRules>();
        let output = Arc::new(OutputBudget::new(exact));
        let hit = detached.prepare_with_budget(&output).unwrap();
        assert!(detached.prepare_with_budget(&output).is_err());
        let uses = [PreparedRuleUse {
            rules: &hit,
            token: "color:red",
            span: (0, 5),
            source: None,
        }];
        assert_eq!(
            builder
                .combine_prepared_to_optimized_css_string(&uses)
                .unwrap(),
            ".color\\:red{color:red}"
        );
        drop(hit);
        assert!(detached.prepare_with_budget(&output).is_ok());
        assert!(
            detached
                .prepare_with_budget(&Arc::new(OutputBudget::new(exact - 1)))
                .is_err()
        );
    }

    #[test]
    fn cached_expansion_cost_cannot_bypass_build_quota_and_miss_errors_keep_order() {
        use super::super::generation_cache::{CacheScope, GenerationCache};
        use crate::core::{ScrollDefinition, spell::ExpansionBudget};
        let optimizer = LightningCssOptimizer::new_from("defaults").unwrap();
        let animations = std::collections::HashMap::<String, String>::new();
        let builder = CssBuilder::new(&optimizer, &None, &animations).unwrap();
        let scope = CacheScope::new(Some(GenerationCache::shared()));
        let scrolls = Some(std::collections::HashMap::from([(
            "pair".into(),
            ScrollDefinition {
                spells: vec!["color:red".into(), "color:blue".into()],
                spells_by_args: None,
                declared_property: false,
            },
        )]));
        let source = SourceFile::new(None, "first".into(), "pair".into()).unwrap();
        let source = Arc::new(source);
        builder
            .prepare_cached_classes(
                &scope,
                vec![("pair".into(), (0, 4))],
                &HashSet::new(),
                &scrolls,
                Some(source),
                true,
            )
            .unwrap();
        *builder.expansion.lock().unwrap() = ExpansionBudget::new(1);
        let current = Arc::new(SourceFile::new(None, "current".into(), "pair".into()).unwrap());
        let error = builder
            .prepare_cached_classes(
                &scope,
                vec![("pair".into(), (2, 4))],
                &HashSet::new(),
                &scrolls,
                Some(current.clone()),
                true,
            )
            .err()
            .unwrap();
        assert!(matches!(error, GrimoireCssError::ResourceLimit { .. }));
        assert!(Arc::ptr_eq(error.source().unwrap(), &current));
        // A prior miss must fail before a later hit consumes its allowance.
        let error = builder
            .prepare_cached_classes(
                &scope,
                vec![("color:red]".into(), (0, 6)), ("pair".into(), (7, 4))],
                &HashSet::new(),
                &scrolls,
                Some(current),
                true,
            )
            .err()
            .unwrap();
        assert!(
            matches!(error, GrimoireCssError::CompileError { span: (0, 6), .. }),
            "{error:?}"
        );
    }

    #[test]
    fn prepared_rules_reorder_uses_and_keep_authored_base_and_media_order() {
        let optimizer = LightningCssOptimizer::new_from("defaults").unwrap();
        let animations = std::collections::HashMap::<String, String>::new();
        let builder = CssBuilder::new(&optimizer, &None, &animations).unwrap();
        let spells = spells(&["md__color:blue", "color:red", "sm__color:green"], None);
        let rules = builder.prepare_rules(&spells).unwrap();
        let uses: Vec<_> = [2, 1, 0]
            .into_iter()
            .map(|index| PreparedRuleUse {
                rules: &rules[index],
                token: &spells[index].raw_spell,
                span: (0, 1),
                source: None,
            })
            .collect();
        assert_eq!(
            builder
                .combine_prepared_to_optimized_css_string(&uses)
                .unwrap(),
            r".color\:red{color:red}@media (width>=640px){.sm__color\:green{color:green}}@media (width>=768px){.md__color\:blue{color:#00f}}"
        );
    }

    #[test]
    fn prepared_batch_reservation_follows_the_last_shared_rule_and_failed_admission() {
        let optimizer = LightningCssOptimizer::new_from("defaults").unwrap();
        let animations = std::collections::HashMap::<String, String>::new();
        let builder = CssBuilder::new(&optimizer, &None, &animations).unwrap();
        let spells = spells(&["color:red", "color:blue"], None);
        let bytes = r".color\:red{color:red;}.color\:blue{color:blue;}".len()
            + 2 * (size_of::<PreparedRules>() + size_of::<PieceRange>());
        let budget = Arc::new(OutputBudget::new(bytes));
        let mut rules = builder.prepare_rules_with_budget(&spells, &budget).unwrap();
        assert!(Arc::ptr_eq(&rules[0].payload, &rules[1].payload));
        let last = rules.pop().unwrap();
        drop(rules);
        assert!(budget.reserve(bytes).is_err());
        drop(last);
        drop(budget.reserve(bytes).unwrap());
        let tiny = Arc::new(OutputBudget::new(bytes - 1));
        assert!(matches!(
            builder.prepare_rules_with_budget(&spells, &tiny),
            Err(GrimoireCssError::ResourceLimit { .. })
        ));
        drop(tiny.reserve(bytes - 1).unwrap());
    }

    #[test]
    fn prepared_optimizer_errors_use_the_current_project_origin_after_reordering() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct RejectGreen(AtomicBool);
        impl CssOptimizer for RejectGreen {
            fn optimize(&self, _css: &str) -> Result<String, GrimoireCssError> {
                Err(GrimoireCssError::InvalidInput(
                    "optimizer rejected output".into(),
                ))
            }
            fn validate(&self, css: &str) -> Result<(), GrimoireCssError> {
                if self.0.load(Ordering::Relaxed) && css.contains("green") {
                    Err(GrimoireCssError::InvalidInput("rejected green".into()))
                } else {
                    Ok(())
                }
            }
        }
        let optimizer = RejectGreen(AtomicBool::new(false));
        let animations = std::collections::HashMap::<String, String>::new();
        let builder = CssBuilder::new(&optimizer, &None, &animations).unwrap();
        let spells = spells(&["color:blue", "color:red", "color:green"], None);
        let rules = builder.prepare_rules(&spells).unwrap();
        let green = Arc::new(
            SourceFile::new(
                None,
                "project-green".into(),
                format!("{}color:green", " ".repeat(140)),
            )
            .unwrap(),
        );
        let other = Arc::new(
            SourceFile::new(None, "project-other".into(), "color:blue color:red".into()).unwrap(),
        );
        let uses = [
            PreparedRuleUse {
                rules: &rules[2],
                token: "color:green",
                span: (140, 7),
                source: Some(&green),
            },
            PreparedRuleUse {
                rules: &rules[1],
                token: "color:red",
                span: (7, 5),
                source: Some(&other),
            },
            PreparedRuleUse {
                rules: &rules[0],
                token: "color:blue",
                span: (0, 6),
                source: Some(&other),
            },
        ];
        optimizer.0.store(true, Ordering::Relaxed);
        let error = builder
            .combine_prepared_to_optimized_css_string(&uses)
            .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::CompileError { span: (140, 7), .. }
        ));
        assert!(Arc::ptr_eq(error.source().unwrap(), &green));
    }

    #[test]
    fn rejected_ambient_generation_consumes_the_build_validation_budget() {
        let optimizer = LightningCssOptimizer::new_from("defaults").unwrap();
        let animations = HashMap::<String, String>::new();
        let mut builder = CssBuilder::new(&optimizer, &None, &animations).unwrap();
        *builder.ambient_expansion.get_mut().unwrap() = ExpansionBudget::new(1);
        let source = Arc::new(SourceFile::new(None, "fixture".into(), String::new()).unwrap());
        let check = |raw: &str| {
            builder.ambient_problem(raw, (0, raw.len()), &HashSet::new(), &None, &source)
        };
        assert!(check("{:not()}color:red").unwrap().is_some());
        assert!(matches!(
            check("{:not()}color:blue"),
            Err(GrimoireCssError::ResourceLimit { .. })
        ));
    }
}
