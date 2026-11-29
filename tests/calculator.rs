use swarm_ai::calculator::evaluate;
#[test]
fn precedence_parentheses_and_unary_signs() {
    for (expression, value) in [
        ("2+3*4", 14.0),
        ("-(2+3)*-4", 20.0),
        ("10%3+--2", 3.0),
        ("30/3/2", 5.0),
        (" +(.25 + .75) ", 1.0),
    ] {
        assert_eq!(evaluate(expression), Ok(value));
    }
}
#[test]
fn rejects_malformed_and_non_arithmetic_inputs() {
    for expression in [
        "", "()", "1(2)", "1 2", "1+", "(1", "1)", "1..0", "2/0", "2%0", "2**3", "x+2",
    ] {
        assert!(evaluate(expression).is_err(), "{expression}");
    }
}
