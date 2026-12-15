use std::{env, error, fs::File};

use titanc_lex::Lexer;

fn main() -> Result<(), Box<dyn error::Error>> {
    let mut args = env::args_os();
    let _ = args.next();

    let file_path = args.next().ok_or("Must provide a file path.")?;

    let file = File::open(&*file_path)?;

    let lexer = Lexer::new(file);

    for result in lexer {
        let token = match result {
            Ok(t) => t,
            Err(error) => return Err(Box::new(error)),
        };

        print!("|{token}");
    }
    println!();

    Ok(())
}
