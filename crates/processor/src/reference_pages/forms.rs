//! The second forms of the models on their reference pages: classifier
//! tables and rows, the matrix filter's query form and the fuzzy model's
//! short form.

pub(super) const QUERY_FORM: &str = "
## `matrix filter › query form`

The same model shorter: filters under the name of their list, the condition as one text, outputs as functions. It \
is translated into the form above at load; `decyra model-form [--resolved] <file>` prints the translated model.

```yaml
types:
  CH_count: {type: int, min: 0, max: 255}
lists: [{name: M_Card_Hist, columns: [Timestamp, AmountX100, FraudMark, MCC]}]
M_Card_Hist:
  - outputs: {CH_count: COUNT()}
  - where: Timestamp < $Timestamp AND FraudMark = 0
    outputs: {CH_oldest: {is: MIN(Timestamp), onEmpty: default}}
  - where: POSDIFF($Timestamp, Timestamp) <= 43200
    scan: last
    count: 50
    outputs: {CH_MCC_count_3h: DISTINCT(MCC)}
```

| Part | What it is | Example |
|---|---|---|
| a column name | the column of the row | `Timestamp` |
| `$name` | the field of the `from` record | `$Timestamp` |
| `@name` | the output of an earlier filter | `@CH_count` |
| `\"…\"`, a number | a text, a number | `\"2\"`, `12` |
| `=`, `<>` (`!=`), `<`, `<=`, `>`, `>=` | comparisons | `FraudMark = 0` |
| `IN (…)`, `NOT IN (…)` | one of the values | `Reason IN (\"0\", \"1\")` |
| `CONTAINS`, `NOT CONTAINS`, `BEGINS_WITH`, `ENDS_WITH` | text tests | `MCC BEGINS_WITH \"5\"` |
| `AND`, `OR`, `NOT`, `( )` | combined conditions | `A = 1 AND (B = 2 OR C = 3)` |
| `POSDIFF($of, column)` | max(0, of − column) | `POSDIFF($Timestamp, Timestamp) <= 43200` |
| `ABSDIFF(column, $of)` | the absolute difference | `ABSDIFF(Amount, $Amount) < 100` |
| `LEN(column)` | the number of characters of the column's text | `LEN(Value) <= 4` |
| `NUMBER(column)`, `TEXT(column)` | compare as a number / as text | `NUMBER(Code) > 10` |
| `MINUTES(n)`, `HOURS(n)`, `DAYS(n)`, `WEEKS(n)` | a time span as seconds (folded) | `POSDIFF($Timestamp, Timestamp) <= HOURS(12)` |
| `IGNORE_CASE` | after a condition: case-insensitive | `Name = $Name IGNORE_CASE` |
| `WILDCARDS STAR`, `WILDCARDS GLOB` | after a condition: `*` (and `?`) as wildcards | `Ip = $Ip WILDCARDS STAR` |
| `CATEGORIES (\"…\", …)` | after a condition: the column holds names of these categories | `Kind = $Kind CATEGORIES (\"Primary\", \"Secondary\")` |

A list whose name `types` declares as a table (`{type: matrix, spec: {columns: […]}}`) takes its columns from it: \
it needs no `columns` in `lists`, nor a `lists` entry at all; written `columns` win.

Without `where` every row counts.

`defaults: {filter: {…}, output: {…}, byFunction: {…}}`: settings of every filter, of every output, and per output \
function how its result is stored when the output says nothing (`byFunction: {COUNT: {type: int, clamp: [0, 255]}, \
BOUNDED_SUM: {type: int}}`; an int bounded sum without `clamp` takes its own bounds). An output's own settings win, \
then the set's declaration of that name, then `byFunction`, then `output`; an output that says any of `type`, \
`clamp`, `round` takes nothing of `byFunction`.

A model without `types` takes the types of the formula set that binds its block (`- block: <name>`; written into \
the bundle when the solution compiles) for its `$` fields, outputs and list columns; a block that sets with different \
types bind needs `types: {use: <catalogue>}` in its model. Compared as numbers: against a number, a `$` field of a declared number type, \
and with `<`, `<=`, `>`, `>=` against a `$` field; else as text.

| Output function | What it gives |
|---|---|
| `COUNT()` | the number of rows that pass |
| `SIGNAL()` | whether any row passes |
| `DISTINCT(c)` | the number of distinct values |
| `MIN(c)`, `MAX(c)`, `LAST(c)` | the smallest, largest, last value |
| `SUM(c)`, `BOUNDED_SUM(c, lo, hi)` | the sum (each value bounded) |
| `MEAN(c)`, `STDDEV(c[, SAMPLE])`, `ZSCORE(c, $field[, SAMPLE])` | mean, standard deviation, z-score |
| `TEXT(c[, \"separator\"])`, `VALUES(c)` | the values joined, the values as a list |
| `ROWS()`, `LAST_ROW()`, `ROW_NUMBERS()` | the rows, the last row's number, the rows' numbers |

An output is `name: FUNCTION(…)` or `name: {is: FUNCTION(…), …}` with any output setting above (`onEmpty`, \
`default`, `type`, `round`, `clamp`, …). An output's type may come from `types:` of the model or a type catalogue \
(`types: {use: <catalogue>}`): `int` gives `type: int` with its `round` and `min`/`max` as `clamp`, `float` \
`type: float`, `bool` `type: bool`.
";

pub(super) const SHORT_FORM: &str = "
## `fuzzy › short form`

The same model shorter: `inputs`, `outputs` and `terms` as maps from name to settings (the written order is kept), \
a term as what it says. Both forms are the same model; `decyra fmt` keeps the form as written.

```yaml
inputs:
  Amount:
    range: [0, 2000]
    terms:
      above100: {ramp: [85, 95]}
      medium: {trapezoid: [200, 250, 400, 450]}
      curve: {points: {0: 0, 100: 0.4, 300: 1}}
      gt_250: x > 250
      _gt_250: not gt_250
  C_MCCrisk:
    categories: [unknown, low, medium, high, veryHigh]
    terms:
      highAll: [high, veryHigh]
outputs:
  RuleAlert: {defuzzify: degrees, terms: ['false', 'true'], scale: 1000, rounding: halfEven}
```

| A term written as | is | Example |
|---|---|---|
| `x > n`, `x >= n`, `x < n`, `x <= n`, `x = n` | `gt`, `ge`, `lt`, `le`, `eq` (quoted, `x` may be left out) | `gt_250: x > 250` |
| `not <term>` | `not` of an earlier term | `_low: not low` |
| a list of names | `oneOf` | `highAll: [high, veryHigh]` |
| `{ramp: [a, b]}` | 0 at a, 1 at b, a line between, outside the ends; a > b falls | `above100: {ramp: [85, 95]}` |
| `{points: {x: degree, …}}` | `points` as a map (rising values; outside them the first / last degree) | `curve: {points: {0: 0, 100: 0.4}}` |
| a map number → degree | the same `points`, written bare | `above100: {85: 0, 95: 1}` |
| nothing | the name only (a `degrees` or `list` output's term) | `big:` |
| a map of the keys above (`triangle`, `trapezoid`, `direct`, …) | that term | `medium: {trapezoid: [200, 250, 400, 450]}` |

A category of an input with `categories` is a term of its name without being written (`IF mcc IS high`), unless a \
term has that name.

`defaults: {output: {…}}` holds settings every output shares (e.g. `{combine: max, type: int, clamp: [0, 65535], \
scale: 1000, rounding: halfEven}`); an output's own keys win.
";

pub(super) const CLASSIFY_FORMS: &str = "
## `classifier › tables and short forms`

Rows a model needs more than once are written once under `tables:` and read by a classifier with `table: <name>` (or \
`table: [a, b]`: the rows of a, then b; a classifier's own `entries` come first). A table is a list of entries, or \
`{entries, …}` with classifier settings (`numericRanges`, `categories`, `default`, …) and `rowDefaults` for its rows; \
a classifier's own setting wins over its table's.

```yaml
tables:
  risk_levels: {lowRisk: L, mediumRisk: M, highRisk: H}
  countries: {lookup: {include: lists/countries.yaml}}
classifiers:
  - {name: level, field: RISK, table: risk_levels, default: unknown}
  - name: asn
    numericRanges: true
    entries:
      unknown: 0
      generic: [3303, 6730, 8758]
```

| Written as | is | Example |
|---|---|---|
| `entries` as a map | one row per class: `{to: <class>, values: [<value(s)>]}`, in the written order | `{lowRisk: L, highRisk: [H, X]}` |
| a table that is only a map | its entries | `risk_levels: {lowRisk: L}` |
| `lookup:` (a table key, or an item `- lookup: {…}` in an `entries` list) | one row per key: source value → class name, in the written order | `{4: Afghanistan, 248: AlandIslands}` |
| a number as a value | its text | `4` is `\"4\"` |
| `[]` as the values | the row for the empty or missing value | `none: []` |

Without `categories`, a classifier reading a table has its `default` first and then the classes of its rows in the \
order they first appear (an `index` classifier: the classes first, its `default` last). Written `categories` win.
";
