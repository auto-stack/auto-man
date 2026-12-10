#[cfg(test)]
mod tests {
    use auto_ace_config::parse_atom;
    use auto_host_runtime::util::pretty;

    #[test]
    fn test_read_config() {
        let config = r#"
            name: "hello"
            version: "0.1.0"

            exe("hello") {
                dir: "src"
                main: "main.c"
            }
        "#;

        let auto = parse_atom(config).unwrap();
        println!("{:?}", auto);
        println!("{}", pretty(&format!("{:?}", auto)));
    }
}
