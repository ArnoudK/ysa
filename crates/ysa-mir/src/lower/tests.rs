mod calls;
mod control_flow;
mod errors;
mod incremental;
mod values;

trait Required<T> {
    fn required(self) -> T;
}

impl<T, E: std::fmt::Debug> Required<T> for Result<T, E> {
    fn required(self) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("test operation failed: {error:?}"),
        }
    }
}

trait RequiredError<E> {
    fn required_error(self) -> E;
}

impl<T, E> RequiredError<E> for Result<T, E> {
    fn required_error(self) -> E {
        let Err(error) = self else {
            panic!("test expected an error");
        };
        error
    }
}
