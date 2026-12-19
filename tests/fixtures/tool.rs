use std::{io::{BufRead,Read,Write},time::Duration,thread};

fn main(){
    match std::env::args().nth(1).as_deref(){
        Some("slow")=>thread::sleep(Duration::from_secs(15)),
        Some("test")=>{
            thread::sleep(Duration::from_millis(250));
            println!("src/mod.rs:3:2: warning: unused code");
            println!("test result: ok. 17 passed; 0 failed; 1 ignored");
            println!("password=must-not-be-saved");
        }
        Some("lsp")=>{
            let mut input=std::io::stdin().lock();
            let mut id=0;
            loop{
                let mut line=String::new();
                if input.read_line(&mut line).unwrap()==0{break;}
                let n:usize=line.split_once(':').unwrap().1.trim().parse().unwrap();
                line.clear();
                input.read_line(&mut line).unwrap();
                let mut bytes=vec![0;n];
                input.read_exact(&mut bytes).unwrap();
                let msg=String::from_utf8(bytes).unwrap();
                if !msg.contains("\"id\":"){continue;}
                id+=1;
                let reply=if msg.contains("\"initialize\""){r#"{"capabilities":{}}"#}
                    else if msg.contains("textDocument/hover"){r#"{"contents":{"value":"fn hello()","kind":"plaintext"}}"#}
                    else if msg.contains("textDocument/diagnostic"){r#"{"items":[{"range":{"start":{"line":4,"character":7}},"message":"unexpected token","severity":2}]}"#}
                    else{r#"[{"uri":"file:///unrelated/secret","range":{"start":{"line":0,"character":0}}}]"#};
                let body=format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{reply}}}"#);
                print!("Content-Length: {}\r\n\r\n{}",body.len(),body);
                std::io::stdout().flush().unwrap();
            }
        }
        _=>std::process::exit(1)
    }
}
